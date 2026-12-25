#define WIN32_LEAN_AND_MEAN
#define UNICODE
#define _UNICODE
#include <windows.h>
#include <cfgmgr32.h>
#include <newdev.h>
#include <setupapi.h>
#include <cwctype>
#include <string>
#include <vector>

namespace {
constexpr wchar_t hardware[] = L"Root\\MttVDD\0"; // REG_MULTI_SZ has two terminators
constexpr wchar_t registry[] = L"SOFTWARE\\LightOS\\RemoteDesktop\\MttVDD";
constexpr wchar_t ownerValue[] = L"OwnedDevice";
constexpr wchar_t stagedValue[] = L"StagedPackage";
constexpr wchar_t packageValue[] = L"OwnedPackage";
constexpr DEVPROPKEY ownerProperty = {{0x93d11c49, 0x34be, 0x488a, {0x97, 0x94, 0x4f, 0xad, 0x5c, 0x57, 0x71, 0xb0}}, 2};
constexpr BYTE ownerTag = 1;

struct Devices {
  HDEVINFO list;
  ~Devices() { if (list != INVALID_HANDLE_VALUE) SetupDiDestroyDeviceInfoList(list); }
};

bool same(const std::wstring &a, const std::wstring &b) { return !_wcsicmp(a.c_str(), b.c_str()); }

std::wstring instance(HDEVINFO list, SP_DEVINFO_DATA &node) {
  wchar_t value[MAX_DEVICE_ID_LEN] = {};
  return SetupDiGetDeviceInstanceIdW(list, &node, value, MAX_DEVICE_ID_LEN, nullptr) ? value : L"";
}

int virtualAdapterKind(HDEVINFO list, SP_DEVINFO_DATA &node) {
  wchar_t ids[4096] = {};
  DWORD type = 0;
  if (!SetupDiGetDeviceRegistryPropertyW(list, &node, SPDRP_HARDWAREID, &type,
        reinterpret_cast<PBYTE>(ids), sizeof(ids) - 2 * sizeof(wchar_t), nullptr) || type != REG_MULTI_SZ)
    return 0;
  for (auto p = ids; *p; p += wcslen(p) + 1) {
    if (!_wcsicmp(p, hardware) || !_wcsicmp(p, L"MttVDD")) return 1;
    if (!_wcsicmp(p, L"Root\\GTIddDriver") || !_wcsicmp(p, L"Root\\GameViewerIddDriver")) return 2;
  }
  return 0;
}

DWORD enumerateMtt(HDEVINFO list, std::vector<SP_DEVINFO_DATA> &nodes) {
  if (list == INVALID_HANDLE_VALUE) return GetLastError();
  for (DWORD index = 0;; ++index) {
    SP_DEVINFO_DATA node = {sizeof(node)};
    if (!SetupDiEnumDeviceInfo(list, index, &node)) {
      const auto error = GetLastError();
      return error == ERROR_NO_MORE_ITEMS ? ERROR_SUCCESS : error;
    }
    if (virtualAdapterKind(list, node) == 1) nodes.push_back(node);
  }
}

bool started(SP_DEVINFO_DATA &node) {
  ULONG status = 0, problem = 0;
  return CM_Get_DevNode_Status(&status, &problem, node.DevInst, 0) == CR_SUCCESS && (status & DN_STARTED);
}

std::wstring publishedInf(HDEVINFO list, SP_DEVINFO_DATA &node) {
  auto key = SetupDiOpenDevRegKey(list, &node, DICS_FLAG_GLOBAL, 0, DIREG_DRV, KEY_QUERY_VALUE);
  if (key == INVALID_HANDLE_VALUE) return {};
  wchar_t value[MAX_PATH] = {};
  DWORD bytes = sizeof(value);
  const auto result = RegGetValueW(key, nullptr, L"InfPath", RRF_RT_REG_SZ, nullptr, value, &bytes);
  RegCloseKey(key);
  return result == ERROR_SUCCESS ? value : L"";
}

bool oemInf(const std::wstring &value) {
  if (value.size() < 8 || value.size() > 17 || _wcsnicmp(value.c_str(), L"oem", 3) ||
      _wcsicmp(value.c_str() + value.size() - 4, L".inf")) return false;
  for (size_t i = 3; i + 4 < value.size(); ++i)
    if (value[i] < L'0' || value[i] > L'9') return false;
  return true;
}

std::wstring stored(const wchar_t *name) {
  wchar_t value[MAX_DEVICE_ID_LEN + MAX_PATH + 4] = {};
  DWORD bytes = sizeof(value);
  if (RegGetValueW(HKEY_LOCAL_MACHINE, registry, name, RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
        nullptr, value, &bytes) != ERROR_SUCCESS) return {};
  return value;
}

DWORD record(const std::wstring &value, const wchar_t *name = ownerValue) {
  HKEY key = nullptr;
  auto result = RegCreateKeyExW(HKEY_LOCAL_MACHINE, registry, 0, nullptr, 0,
      KEY_SET_VALUE | KEY_WOW64_64KEY, nullptr, &key, nullptr);
  if (result != ERROR_SUCCESS) return result;
  result = value.empty() ? RegDeleteValueW(key, name) :
      RegSetValueExW(key, name, 0, REG_SZ, reinterpret_cast<const BYTE *>(value.c_str()),
                    static_cast<DWORD>((value.size() + 1) * sizeof(wchar_t)));
  RegCloseKey(key);
  return result == ERROR_FILE_NOT_FOUND && value.empty() ? ERROR_SUCCESS : result;
}

// An OEM name can be reused once an INF is removed. Keep the identity of
// the exact INF file from the Driver Store publication, not just its alias.
std::wstring packageIdentity(const std::wstring &package) {
  if (!oemInf(package)) return {};
  wchar_t windows[MAX_PATH] = {};
  const auto length = GetSystemWindowsDirectoryW(windows, MAX_PATH);
  if (!length || length >= MAX_PATH) return {};
  const auto path = std::wstring(windows, length) + L"\\INF\\" + package;
  const auto file = CreateFileW(path.c_str(), FILE_READ_ATTRIBUTES,
      FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE, nullptr,
      OPEN_EXISTING, FILE_FLAG_OPEN_REPARSE_POINT, nullptr);
  if (file == INVALID_HANDLE_VALUE) return {};
  BY_HANDLE_FILE_INFORMATION info{};
  const bool ok = GetFileInformationByHandle(file, &info);
  CloseHandle(file);
  if (!ok || (info.dwFileAttributes & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY))) return {};
  return package + L"|" + std::to_wstring(info.dwVolumeSerialNumber) + L":" +
      std::to_wstring(info.nFileIndexHigh) + L":" + std::to_wstring(info.nFileIndexLow) + L":" +
      std::to_wstring(info.ftCreationTime.dwHighDateTime) + L":" + std::to_wstring(info.ftCreationTime.dwLowDateTime);
}

struct Operation {
  HANDLE mutex = CreateMutexW(nullptr, FALSE, L"Global\\LightOSRemoteDesktop.MttVDD");
  bool acquired = false;
  Operation() {
    if (!mutex) return;
    const auto result = WaitForSingleObject(mutex, 0);
    acquired = result == WAIT_OBJECT_0 || result == WAIT_ABANDONED;
  }
  ~Operation() { if (acquired) ReleaseMutex(mutex); if (mutex) CloseHandle(mutex); }
};
DWORD stagePackage(const wchar_t *inf, std::wstring &package, bool &created) {
  wchar_t destination[MAX_PATH] = {};
  wchar_t *name = nullptr;
  created = SetupCopyOEMInfW(inf, nullptr, SPOST_PATH, SP_COPY_NOOVERWRITE,
                            destination, MAX_PATH, nullptr, &name);
  const auto error = created ? ERROR_SUCCESS : GetLastError();
  if (!created && error != ERROR_FILE_EXISTS) return error;
  const auto file = wcsrchr(destination, L'\\');
  package = name ? name : file ? file + 1 : destination;
  return oemInf(package) ? ERROR_SUCCESS : ERROR_INVALID_DATA;
}

// Decline operations that Windows would otherwise send to an invisible
// UI. This does not suppress signature checks or authorize a publisher.
struct NonInteractive {
  bool enabled;
  BOOL previous = FALSE;
  explicit NonInteractive(bool quiet) : enabled(quiet) {
    if (enabled) previous = SetupSetNonInteractiveMode(TRUE);
  }
  ~NonInteractive() { if (enabled) SetupSetNonInteractiveMode(previous); }
};
}

extern "C" bool lrd_vdd_owned() {
  return !stored(ownerValue).empty() || !stored(stagedValue).empty();
}

extern "C" int lrd_vdd_adapter_kind(const wchar_t *interfacePath) {
  Devices adapters{SetupDiCreateDeviceInfoList(nullptr, nullptr)};
  if (adapters.list == INVALID_HANDLE_VALUE) return 0;
  SP_DEVICE_INTERFACE_DATA entry = {sizeof(entry)};
  if (!SetupDiOpenDeviceInterfaceW(adapters.list, interfacePath, 0, &entry)) return 0;
  DWORD size = 0;
  SetupDiGetDeviceInterfaceDetailW(adapters.list, &entry, nullptr, 0, &size, nullptr);
  if (size < sizeof(SP_DEVICE_INTERFACE_DETAIL_DATA_W) || size > 65536) return 0;
  std::vector<BYTE> buffer(size);
  auto detail = reinterpret_cast<SP_DEVICE_INTERFACE_DETAIL_DATA_W *>(buffer.data());
  detail->cbSize = sizeof(*detail);
  SP_DEVINFO_DATA node = {sizeof(node)};
  if (!SetupDiGetDeviceInterfaceDetailW(adapters.list, &entry, detail, size, nullptr, &node)) return 0;
  return virtualAdapterKind(adapters.list, node);
}

extern "C" DWORD lrd_vdd_stage_package(const wchar_t *inf) {
  Operation op;
  if (!op.acquired) return ERROR_BUSY;
  std::wstring package;
  bool created = false;
  const auto error = stagePackage(inf, package, created);
  if (error != ERROR_SUCCESS || !created) return error;
  const auto identity = packageIdentity(package);
  if (!identity.empty()) record(identity, stagedValue);
  return ERROR_SUCCESS;
}

extern "C" bool lrd_vdd_supported() {
  USHORT process = 0, native = 0;
  if (!IsWow64Process2(GetCurrentProcess(), &process, &native) || native != IMAGE_FILE_MACHINE_AMD64) return false;
  using Version = LONG (WINAPI *)(OSVERSIONINFOW *);
  auto version = reinterpret_cast<Version>(GetProcAddress(GetModuleHandleW(L"ntdll.dll"), "RtlGetVersion"));
  OSVERSIONINFOW info{};
  info.dwOSVersionInfoSize = sizeof(info);
  return version && version(&info) == 0 && info.dwMajorVersion >= 10 && info.dwBuildNumber >= 19041;
}

extern "C" DWORD lrd_vdd_install(const wchar_t *inf, bool quiet) {
  Operation op;
  if (!op.acquired) return ERROR_BUSY;
  NonInteractive noninteractive(quiet);
  Devices all{SetupDiGetClassDevsW(nullptr, nullptr, nullptr, DIGCF_ALLCLASSES)};
  std::vector<SP_DEVINFO_DATA> nodes;
  const auto enumeration = enumerateMtt(all.list, nodes);
  if (enumeration != ERROR_SUCCESS) return enumeration;
  if (nodes.size() > 1) return ERROR_DUP_NAME;
  if (!nodes.empty()) {
    auto &node = nodes.front();
    if (started(node)) return ERROR_SUCCESS;
    ULONG status = 0, problem = 0;
    if (CM_Get_DevNode_Status(&status, &problem, node.DevInst, 0) != CR_SUCCESS ||
        problem != CM_PROB_DISABLED) return ERROR_DEVICE_NOT_AVAILABLE;
    SP_PROPCHANGE_PARAMS change = {{sizeof(SP_CLASSINSTALL_HEADER), DIF_PROPERTYCHANGE},
                                   DICS_ENABLE, DICS_FLAG_GLOBAL, 0};
    if (!SetupDiSetClassInstallParamsW(all.list, &node, &change.ClassInstallHeader, sizeof(change)) ||
        !SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, all.list, &node)) return GetLastError();
    return ERROR_SUCCESS;
  }
  GUID displayClass{};
  wchar_t className[MAX_CLASS_NAME_LEN] = {};
  if (!SetupDiGetINFClassW(inf, &displayClass, className, MAX_CLASS_NAME_LEN, nullptr)) return GetLastError();
  Devices device{SetupDiCreateDeviceInfoList(&displayClass, nullptr)};
  if (device.list == INVALID_HANDLE_VALUE) return GetLastError();
  SP_DEVINFO_DATA root = {sizeof(root)};
  if (!SetupDiCreateDeviceInfoW(device.list, className, &displayClass, nullptr, nullptr, DICD_GENERATE_ID, &root) ||
      !SetupDiSetDeviceRegistryPropertyW(device.list, &root, SPDRP_HARDWAREID,
                                        reinterpret_cast<const BYTE *>(hardware), sizeof(hardware))) return GetLastError();

  std::wstring package;
  bool addedPackage = false;
  const auto staged = stagePackage(inf, package, addedPackage);
  if (staged != ERROR_SUCCESS) return staged;
  const auto identity = packageIdentity(package);
  const bool ownedPackage = !identity.empty() && (addedPackage || same(identity, stored(stagedValue)));
  bool registered = false;
  const auto result = [&]() -> DWORD {
    if (!SetupDiCallClassInstaller(DIF_REGISTERDEVICE, device.list, &root)) return GetLastError();
    registered = true;
    SP_DEVINSTALL_PARAMS_W params = {sizeof(params)};
    if (!SetupDiGetDeviceInstallParamsW(device.list, &root, &params)) return GetLastError();
    params.Flags |= DI_ENUMSINGLEINF | (quiet ? DI_QUIETINSTALL : 0);
    if (wcscpy_s(params.DriverPath, inf)) return ERROR_BUFFER_OVERFLOW;
    if (!SetupDiSetDeviceInstallParamsW(device.list, &root, &params) ||
        !SetupDiBuildDriverInfoList(device.list, &root, SPDIT_COMPATDRIVER)) return GetLastError();
    SP_DRVINFO_DATA_W driver = {sizeof(driver)};
    if (!SetupDiEnumDriverInfoW(device.list, &root, SPDIT_COMPATDRIVER, 0, &driver)) return GetLastError();
    BOOL reboot = FALSE;
    // Bind only the node just created. Windows verifies the catalog and may
    // prompt locally; do not change signing policy or publisher trust.
    if (!DiInstallDevice(nullptr, device.list, &root, &driver, 0, &reboot)) return GetLastError();
    const auto id = instance(device.list, root);
    if (id.empty() || !same(publishedInf(device.list, root), package)) return ERROR_INVALID_DATA;
    BYTE tag = ownerTag;
    if (!SetupDiSetDevicePropertyW(device.list, &root, &ownerProperty, DEVPROP_TYPE_BYTE, &tag, 1, 0))
      return GetLastError();
    if (ownedPackage) record(identity, packageValue);
    const auto error = record(id + L"|" + package + (ownedPackage ? L"|1" : L"|0"));
    if (error == ERROR_SUCCESS && ownedPackage) record(L"", stagedValue);
    return error == ERROR_SUCCESS && reboot ? ERROR_SUCCESS_REBOOT_REQUIRED : error;
  }();
  if (result != ERROR_SUCCESS && result != ERROR_SUCCESS_REBOOT_REQUIRED) {
    if (registered) SetupDiCallClassInstaller(DIF_REMOVE, device.list, &root);
    if (addedPackage) SetupUninstallOEMInfW(package.c_str(), 0, nullptr);
  }
  return result;
}

// Retry-safe and conservative: remove only the exact tagged node, only when
// it still binds the recorded OEM INF and no other MttVDD node exists. Never
// force-delete a package: Windows checks for other PnP consumers itself.
DWORD removeStagedPackage() {
  const auto value = stored(stagedValue);
  if (value.empty()) return ERROR_SUCCESS;
  const auto delimiter = value.find(L'|');
  if (delimiter == std::wstring::npos) return ERROR_NOT_FOUND;
  const auto package = value.substr(0, delimiter);
  if (!same(packageIdentity(package), value)) return ERROR_NOT_FOUND;
  Devices all{SetupDiGetClassDevsW(nullptr, nullptr, nullptr, DIGCF_ALLCLASSES)};
  std::vector<SP_DEVINFO_DATA> nodes;
  const auto enumeration = enumerateMtt(all.list, nodes);
  if (enumeration != ERROR_SUCCESS) return enumeration;
  if (!nodes.empty()) return ERROR_NOT_FOUND;
  if (!SetupUninstallOEMInfW(package.c_str(), 0, nullptr)) return GetLastError();
  return record(L"", stagedValue);
}

extern "C" DWORD lrd_vdd_remove() {
  Operation op;
  if (!op.acquired) return ERROR_BUSY;
  const auto value = stored(ownerValue);
  if (value.empty()) return removeStagedPackage();
  const auto first = value.find(L'|');
  const auto last = value.rfind(L'|');
  if (first == std::wstring::npos || first == last || last + 2 != value.size() ||
      (value.back() != L'0' && value.back() != L'1')) return ERROR_INVALID_DATA;
  const auto id = value.substr(0, first);
  const auto package = value.substr(first + 1, last - first - 1);
  if (!oemInf(package)) return ERROR_INVALID_DATA;
  Devices all{SetupDiGetClassDevsW(nullptr, nullptr, nullptr, DIGCF_ALLCLASSES)};
  std::vector<SP_DEVINFO_DATA> nodes;
  const auto enumeration = enumerateMtt(all.list, nodes);
  if (enumeration != ERROR_SUCCESS) return enumeration;
  if (nodes.size() != 1) return ERROR_NOT_FOUND;
  auto &node = nodes.front();
  DEVPROPTYPE type = 0;
  BYTE tag = 0;
  if (!same(instance(all.list, node), id) || !same(publishedInf(all.list, node), package) ||
      !SetupDiGetDevicePropertyW(all.list, &node, &ownerProperty, &type, &tag, 1, nullptr, 0) ||
      type != DEVPROP_TYPE_BYTE || tag != ownerTag) return ERROR_NOT_FOUND;
  const auto identity = stored(packageValue);
  if (value.back() == L'1' && !identity.empty() && !same(identity, packageIdentity(package)))
    return ERROR_NOT_FOUND;
  BOOL reboot = FALSE;
  if (!DiUninstallDevice(nullptr, all.list, &node, 0, &reboot)) return GetLastError();
  DWORD result = ERROR_SUCCESS;
  if (reboot) result = ERROR_SUCCESS_REBOOT_REQUIRED;
  else if (value.back() == L'1') {
    if (identity.empty() || !same(identity, packageIdentity(package))) result = ERROR_NOT_FOUND;
    else if (!SetupUninstallOEMInfW(package.c_str(), 0, nullptr)) result = GetLastError();
  }
  // The tagged node was removed; do not later claim a recycled OEM INF name.
  const auto cleared = record(L"");
  record(L"", packageValue);
  return result == ERROR_SUCCESS ? cleared : result;
}
