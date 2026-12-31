// Both normal fit and the virtual primary use temporary display settings.
// Never write a layout to the registry.
#define WIN32_LEAN_AND_MEAN
#include <algorithm>
#include <cmath>
#include <cstring>
#include <windows.h>
#include <powrprof.h>
#include <powersetting.h>
#include <atomic>
#include <vector>
#include <cwchar>
#include <cstddef>
#include "viewport_nv.h"

namespace {
DisplayTrial trial;
void rememberLayout();
bool layoutChanged();
bool singlePrimary();
void recordLayout();
bool layoutStillOwned();
bool restorePositions();
}

static WCHAR owned[CCHDEVICENAME] = {};
static DEVMODEW original = {}, applied = {};

static bool readMode(const WCHAR *name, DEVMODEW &mode) {
  mode = {};
  mode.dmSize = sizeof(mode);
  return EnumDisplaySettingsExW(name, ENUM_CURRENT_SETTINGS, &mode, 0) != 0;
}

static bool sameMode(const DEVMODEW &a, const DEVMODEW &b) {
  return a.dmPelsWidth == b.dmPelsWidth && a.dmPelsHeight == b.dmPelsHeight &&
         a.dmDisplayOrientation == b.dmDisplayOrientation &&
         a.dmDisplayFrequency == b.dmDisplayFrequency &&
         a.dmBitsPerPel == b.dmBitsPerPel && a.dmPosition.x == b.dmPosition.x &&
         a.dmPosition.y == b.dmPosition.y;
}

extern "C" int lrd_viewport_reset() {
  if (!owned[0])
    return 0;
  DEVMODEW now;
  // Respect a mode change made by the user while sharing.
  if (!readMode(owned, now) || !sameMode(now, applied)) {
    trial.disown();
    owned[0] = 0;
    return 0;
  }
  const bool positionsOwned = layoutStillOwned();
  if (trial.active()) {
    trial.reset();
    if (!readMode(owned, now))
      return -1;
  }
  if (!sameMode(now, original) &&
      ChangeDisplaySettingsExW(owned, &original, nullptr, 0, nullptr) !=
          DISP_CHANGE_SUCCESSFUL)
    return -1;
  trial.disown();
  owned[0] = 0;
  return !positionsOwned || restorePositions() ? 0 : -1;
}

extern "C" bool lrd_virtual_output(const char *name);

extern "C" int lrd_viewport_apply(const char *name, unsigned width,
                                  unsigned height, double, char *target,
                                  size_t length, unsigned maxHz) {
  WCHAR device[CCHDEVICENAME] = {};
  DEVMODEW now;
  if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, name, -1, device,
                           CCHDEVICENAME) ||
      !readMode(device, now) || strlen(name) >= length)
    return -1;
  if (owned[0] && (wcscmp(owned, device) || !sameMode(now, applied))) {
    // Do not restore or override a newly selected local layout.
    if (!wcscmp(owned, device)) {
      trial.disown();
      owned[0] = 0;
    }
    return -2;
  }
  if (!owned[0]) {
    original = now;
    rememberLayout();
  } else if (layoutChanged()) {
    // Do not let a later resize take ownership of a local layout change.
    return -2;
  }
  const DWORD orientation =
      (original.dmPelsWidth < original.dmPelsHeight) == (width < height)
          ? original.dmDisplayOrientation
          : (original.dmDisplayOrientation + 1) % 4;
  const DWORD fields = DM_DISPLAYORIENTATION | DM_PELSWIDTH | DM_PELSHEIGHT |
                       DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
  // Ask the driver about the actual viewport first. Only use a tested
  // mode and never install a custom timing or change the registry.
  DEVMODEW best = now;
  best.dmFields = fields;
  best.dmPelsWidth = width;
  best.dmPelsHeight = height;
  best.dmDisplayOrientation = orientation;
  // Only the temporary MttVDD primary gets a rate preference. Test the
  // exact requested size before falling back to the driver's other modes.
  if (maxHz && lrd_virtual_output(name)) {
    std::vector<DWORD> rates = {maxHz, now.dmDisplayFrequency, 60u};
    for (DWORD i = 0; ; ++i) {
      DEVMODEW mode = {};
      mode.dmSize = sizeof(mode);
      if (!EnumDisplaySettingsExW(device, i, &mode, 0))
        break;
      if (mode.dmBitsPerPel == now.dmBitsPerPel &&
          !(mode.dmDisplayFlags & DM_INTERLACED) &&
          mode.dmPelsWidth == width && mode.dmPelsHeight == height &&
          mode.dmDisplayFrequency > 1)
        rates.push_back(mode.dmDisplayFrequency);
    }
    std::sort(rates.rbegin(), rates.rend());
    rates.erase(std::unique(rates.begin(), rates.end()), rates.end());
    for (DWORD hz : rates) {
      if (hz <= 1)
        continue;
      DEVMODEW smooth = best;
      smooth.dmDisplayFrequency = hz;
      if (ChangeDisplaySettingsExW(device, &smooth, nullptr, CDS_TEST, nullptr) ==
          DISP_CHANGE_SUCCESSFUL) {
        best = smooth;
        break;
      }
    }
  }
  if (best.dmDisplayFrequency == now.dmDisplayFrequency &&
      ChangeDisplaySettingsExW(device, &best, nullptr, CDS_TEST, nullptr) !=
          DISP_CHANGE_SUCCESSFUL)
    best = {};
  // A physical NVIDIA display can expose an independent source surface.
  // Keep regular enumerated modes first. Never try this on a virtual head,
  // a rotated physical output, a clone or an unverified layout.
  if (!best.dmSize && !maxHz && !original.dmPosition.x &&
      !original.dmPosition.y && !original.dmDisplayOrientation &&
      !now.dmDisplayOrientation && now.dmBitsPerPel == 32 &&
      width >= 640 && height >= 480 && singlePrimary() && layoutStillOwned() &&
      !lrd_virtual_output(name)) {
    DEVMODEW source = now;
    if (trial.set(name, width, height, source)) {
      if (readMode(device, applied) &&
          applied.dmPelsWidth == source.dmPelsWidth &&
          applied.dmPelsHeight == source.dmPelsHeight &&
          applied.dmDisplayOrientation == now.dmDisplayOrientation) {
        wcscpy_s(owned, device);
        recordLayout();
        memcpy(target, name, strlen(name) + 1);
        return 0;
      }
      // Drivers may report success and still choose a different surface.
      // Roll it back before trying a standard desktop mode.
    }
  }
  if (trial.active()) {
    if (!trial.reset() || !readMode(device, now))
      return -4;
    wcscpy_s(owned, device);
    applied = now;
    recordLayout();
  }
  struct Candidate {
    double cost;
    DEVMODEW mode;
  };
  std::vector<Candidate> candidates;
  // Prefer the right aspect and penalize undersized modes more heavily:
  // Windows still applies its desktop DPI after the mode switch.
  for (DWORD i = 0; !best.dmSize; ++i) {
    DEVMODEW mode = {};
    mode.dmSize = sizeof(mode);
    if (!EnumDisplaySettingsExW(device, i, &mode, 0))
      break;
    if (mode.dmBitsPerPel != now.dmBitsPerPel ||
        (mode.dmDisplayFlags & DM_INTERLACED) || mode.dmPelsWidth < 400 ||
        mode.dmPelsHeight < 400)
      continue;
    bool turn = (mode.dmPelsWidth < mode.dmPelsHeight) != (width < height);
    if (turn) {
      DWORD w = mode.dmPelsWidth;
      mode.dmPelsWidth = mode.dmPelsHeight;
      mode.dmPelsHeight = w;
    }
    mode.dmDisplayOrientation = orientation;
    mode.dmFields = fields;
    double x = log(double(mode.dmPelsWidth) / width);
    double y = log(double(mode.dmPelsHeight) / height);
    double cost =
        6 * fabs(x - y) + (x < 0 ? -2 * x : x) + (y < 0 ? -2 * y : y) +
        (mode.dmDisplayFrequency == original.dmDisplayFrequency ? 0. : .03) +
        (mode.dmDisplayFrequency < 50 ? 1. : 0.);
    candidates.push_back({cost, mode});
  }
  // CDS_TEST crosses into the display driver. Rank in memory first, keeping
  // the driver's order for ties, then stop at the first supported mode.
  std::stable_sort(candidates.begin(), candidates.end(),
                   [](const Candidate &a, const Candidate &b) {
                     return a.cost < b.cost;
                   });
  for (auto &candidate : candidates) {
    if (ChangeDisplaySettingsExW(device, &candidate.mode, nullptr, CDS_TEST,
                                 nullptr) == DISP_CHANGE_SUCCESSFUL) {
      best = candidate.mode;
      break;
    }
  }
  if (!best.dmSize)
    return -3;
  if (best.dmDisplayFrequency != now.dmDisplayFrequency ||
      best.dmPelsWidth != now.dmPelsWidth ||
      best.dmPelsHeight != now.dmPelsHeight ||
      best.dmDisplayOrientation != now.dmDisplayOrientation) {
    if (ChangeDisplaySettingsExW(device, &best, nullptr, CDS_FULLSCREEN,
                                 nullptr) != DISP_CHANGE_SUCCESSFUL)
      return -3;
    wcscpy_s(owned, device);
    recordLayout();
    if (!readMode(device, applied) || applied.dmPelsWidth != best.dmPelsWidth ||
        applied.dmPelsHeight != best.dmPelsHeight) {
      if (ChangeDisplaySettingsExW(device, &original, nullptr, 0, nullptr) ==
          DISP_CHANGE_SUCCESSFUL)
        owned[0] = 0;
      return -4;
    }
  }
  memcpy(target, name, strlen(name) + 1);
  return 0;
}

// Only a known MttVDD target may become the virtual console. Use CCD paths
// (adapter + target IDs) for ownership, since GDI numbers can change as soon
// as a monitor is attached. Never install a driver or persist a topology.
namespace {
using Path = DISPLAYCONFIG_PATH_INFO;
using Mode = DISPLAYCONFIG_MODE_INFO;
struct Layout {
  std::vector<Path> paths;
  std::vector<Mode> modes;
};

bool readLayout(UINT32 flags, Layout &layout) {
  for (unsigned attempt = 0; attempt < 3; ++attempt) {
    UINT32 n = 0, m = 0;
    if (GetDisplayConfigBufferSizes(flags, &n, &m) != ERROR_SUCCESS ||
        n > 4096 || m > 8192)
      return false;
    layout.paths.resize(n ? n : 1);
    layout.modes.resize(m ? m : 1);
    n = static_cast<UINT32>(layout.paths.size());
    m = static_cast<UINT32>(layout.modes.size());
    LONG result = QueryDisplayConfig(flags, &n, layout.paths.data(), &m,
                                     layout.modes.data(), nullptr);
    if (result == ERROR_INSUFFICIENT_BUFFER)
      continue;
    if (result != ERROR_SUCCESS)
      return false;
    layout.paths.resize(n);
    layout.modes.resize(m);
    return true;
  }
  return false;
}

bool sameTarget(const Path &a, const Path &b) {
  return a.targetInfo.id == b.targetInfo.id &&
         a.targetInfo.adapterId.LowPart == b.targetInfo.adapterId.LowPart &&
         a.targetInfo.adapterId.HighPart == b.targetInfo.adapterId.HighPart;
}

bool sourceName(const Path &path, DISPLAYCONFIG_SOURCE_DEVICE_NAME &source) {
  source.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
  source.header.size = sizeof(source);
  source.header.adapterId = path.sourceInfo.adapterId;
  source.header.id = path.sourceInfo.id;
  return DisplayConfigGetDeviceInfo(&source.header) == ERROR_SUCCESS;
}

bool targetName(const Path &path, DISPLAYCONFIG_TARGET_DEVICE_NAME &target) {
  target.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
  target.header.size = sizeof(target);
  target.header.adapterId = path.targetInfo.adapterId;
  target.header.id = path.targetInfo.id;
  return DisplayConfigGetDeviceInfo(&target.header) == ERROR_SUCCESS;
}

bool unpluggedPlaceholder(const Path &path) {
  DISPLAYCONFIG_TARGET_DEVICE_NAME target = {};
  // Microsoft defines this bit as a forced target with no detectable monitor
  // attached. Its adapter can be an ordinary GPU and still have an active path.
  return targetName(path, target) && target.flags.friendlyNameForced;
}

std::vector<DISPLAY_DEVICEW> virtualDevices() {
  std::vector<DISPLAY_DEVICEW> result;
  DISPLAY_DEVICEW d = {};
  d.cb = sizeof(d);
  for (DWORD i = 0; EnumDisplayDevicesW(nullptr, i, &d, 0); ++i) {
    if (d.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER ||
        _wcsnicmp(d.DeviceID, L"PCI\\", 4) == 0)
      continue;
    if (!_wcsicmp(d.DeviceString, L"Virtual Display Driver") ||
        wcsstr(d.DeviceString, L"MttVDD") || wcsstr(d.DeviceID, L"MttVDD"))
      result.push_back(d);
  }
  return result;
}

extern "C" int lrd_vdd_adapter_kind(const wchar_t *interfacePath);

bool adapterName(const Path &path, DISPLAYCONFIG_ADAPTER_NAME &adapter) {
  adapter.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_ADAPTER_NAME;
  adapter.header.size = sizeof(adapter);
  adapter.header.adapterId = path.targetInfo.adapterId;
  return DisplayConfigGetDeviceInfo(&adapter.header) == ERROR_SUCCESS;
}

int adapterKind(const Path &path) {
  DISPLAYCONFIG_ADAPTER_NAME adapter = {};
  return adapterName(path, adapter) ? lrd_vdd_adapter_kind(adapter.adapterDevicePath) : 0;
}

bool knownExternalVirtual(const Path &path) { return adapterKind(path) == 2; }

bool nonPhysicalOutput(const Path &path) {
  return unpluggedPlaceholder(path) ||
         path.targetInfo.outputTechnology == DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INDIRECT_VIRTUAL ||
         knownExternalVirtual(path);
}

bool onHardwareAdapter(const Path &path) {
  DISPLAYCONFIG_ADAPTER_NAME adapter = {};
  // An indirect driver can report HDMI and its own EDID. Only remove our
  // driver once an active monitor on an actual hardware adapter is confirmed.
  return adapterName(path, adapter) && !_wcsnicmp(adapter.adapterDevicePath, L"\\\\?\\PCI#", 8);
}

bool isVirtual(const Path &path, const std::vector<DISPLAY_DEVICEW> &devices) {
  DISPLAYCONFIG_SOURCE_DEVICE_NAME name = {};
  if (!devices.empty() && sourceName(path, name)) {
    for (const auto &d : devices)
      if (!_wcsicmp(d.DeviceName, name.viewGdiDeviceName))
        return true;
  }
  // A valid but inactive CCD path need not have a GDI source name yet.
  // Identify its PnP adapter by exact hardware ID rather than guessing from
  // output technology, which could match an RDP or other indirect display.
  return adapterKind(path) == 1;
}

bool apply(Layout &layout) {
  if (layout.paths.empty())
    return false;
  auto set = [&](UINT32 operation) {
    return SetDisplayConfig(
        static_cast<UINT32>(layout.paths.size()), layout.paths.data(),
        static_cast<UINT32>(layout.modes.size()),
        layout.modes.empty() ? nullptr : layout.modes.data(),
        SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES | operation);
  };
  return set(SDC_VALIDATE) == ERROR_SUCCESS && set(SDC_APPLY) == ERROR_SUCCESS;
}

// NVAPI and GDI can reposition an adjacent display even after they restore
// the old desktop resolution. Keep the original positions, but only repair
// them if the topology still matches our own last observed change.
struct Placement {
  Path path;
  DEVMODEW mode;
};
using Positions = std::vector<Placement>;
Positions before, last;

bool positions(Positions &result) {
  result.clear();
  Layout layout;
  if (!readLayout(QDC_ONLY_ACTIVE_PATHS, layout) || layout.paths.empty())
    return false;
  for (auto &path : layout.paths) {
    DISPLAYCONFIG_SOURCE_DEVICE_NAME name = {};
    DEVMODEW mode;
    if (!sourceName(path, name) || !readMode(name.viewGdiDeviceName, mode)) {
      result.clear();
      return false;
    }
    result.push_back({path, mode});
  }
  return true;
}

bool matches(const Positions &actual, const Positions &expected,
             bool ignorePositions = false) {
  if (expected.empty() || actual.size() != expected.size())
    return false;
  for (const auto &screen : actual) {
    auto other = std::find_if(expected.begin(), expected.end(),
                              [&](const Placement &item) {
                                return sameTarget(item.path, screen.path);
                              });
    if (other == expected.end())
      return false;
    auto mode = screen.mode;
    if (ignorePositions)
      mode.dmPosition = other->mode.dmPosition;
    if (!sameMode(mode, other->mode))
      return false;
  }
  return true;
}

bool restorePositions() {
  Positions current;
  if (before.size() < 2 || !positions(current) ||
      !matches(current, before, true) || matches(current, before))
    return true;
  Layout layout;
  if (!readLayout(QDC_ONLY_ACTIVE_PATHS, layout) ||
      layout.paths.size() != before.size())
    return false;
  for (auto &path : layout.paths) {
    auto it = std::find_if(before.begin(), before.end(), [&](const Placement &p) {
      return sameTarget(path, p.path);
    });
    if (it == before.end() || path.sourceInfo.modeInfoIdx >= layout.modes.size())
      return false;
    auto &mode = layout.modes[path.sourceInfo.modeInfoIdx];
    if (mode.infoType != DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE ||
        mode.sourceMode.width != it->mode.dmPelsWidth ||
        mode.sourceMode.height != it->mode.dmPelsHeight)
      return false;
    mode.sourceMode.position = it->mode.dmPosition;
  }
  for (auto action : {SDC_VALIDATE, SDC_APPLY}) {
    if (SetDisplayConfig(static_cast<UINT32>(layout.paths.size()),
                         layout.paths.data(),
                         static_cast<UINT32>(layout.modes.size()),
                         layout.modes.data(), action | SDC_USE_SUPPLIED_DISPLAY_CONFIG))
      return false;
  }
  return positions(current) && matches(current, before);
}

void rememberLayout() {
  positions(before);
  last = before;
}
bool singlePrimary() {
  return !before.empty() &&
         std::count_if(last.begin(), last.end(), [](const Placement &item) {
           return !item.mode.dmPosition.x && !item.mode.dmPosition.y;
         }) == 1;
}
// CCD may be unavailable even when ordinary GDI mode changes work.
bool layoutChanged() {
  Positions active;
  return !last.empty() && positions(active) && !matches(active, last);
}
void recordLayout() { positions(last); }
bool layoutStillOwned() {
  Positions active;
  return positions(active) && matches(active, last);
}

// These are local to the short-lived display owner, never the HTTP host.
Layout saved;
Path attached = {};
bool changed = false;

// Remote input can wake the virtual output. Only restore standby if the
// console was already off before this display owner changed the layout.
std::atomic<LONG> consolePower{-1};
ULONG CALLBACK powerChanged(PVOID, ULONG type, PVOID data) {
  if (type == PBT_POWERSETTINGCHANGE && data) {
    const auto *setting = static_cast<const POWERBROADCAST_SETTING *>(data);
    if (setting->DataLength == sizeof(DWORD)) {
      DWORD power;
      memcpy(&power, setting->Data, sizeof(power));
      consolePower = static_cast<LONG>(power);
    }
  }
  return ERROR_SUCCESS;
}

class MonitorPower {
  HPOWERNOTIFY notification = nullptr;
  DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS subscription = {powerChanged, nullptr};
  bool wasOff = false;

public:
  void remember() {
    if (PowerSettingRegisterNotification(&GUID_CONSOLE_DISPLAY_STATE,
            DEVICE_NOTIFY_CALLBACK, &subscription, &notification) != ERROR_SUCCESS)
      return;
    // Registration delivers the initial state asynchronously. An unknown
    // state must never turn off a monitor that was previously lit.
    for (int i = 0; i < 25 && consolePower == -1; ++i)
      Sleep(10);
    wasOff = consolePower == PowerMonitorOff;
  }

  void restoreStandby() {
    if (!wasOff || consolePower == PowerMonitorOff)
      return;
    SendMessageTimeoutW(HWND_BROADCAST, WM_SYSCOMMAND, SC_MONITORPOWER,
                        2, SMTO_ABORTIFHUNG, 20, nullptr);
    for (int i = 0; i < 50 && consolePower != PowerMonitorOff; ++i)
      Sleep(10);
  }

  bool verifyAfterReconnect() {
    if (!wasOff)
      return true;
    // Some drivers wake the console while restoring the original paths.
    // Retry only for those same displays, never a newly attached one.
    Sleep(150);
    if (consolePower != PowerMonitorOff) {
      Layout current;
      if (!readLayout(QDC_ONLY_ACTIVE_PATHS, current) ||
          current.paths.size() != saved.paths.size())
        return false;
      for (const auto &path : current.paths)
        if (std::none_of(saved.paths.begin(), saved.paths.end(),
                         [&](const Path &p) { return sameTarget(p, path); }))
          return false;
      restoreStandby();
    }
    return consolePower == PowerMonitorOff;
  }

  ~MonitorPower() {
    if (notification)
      PowerSettingUnregisterNotification(notification);
  }
};
MonitorPower monitorPower;
}

extern "C" bool lrd_virtual_output(const char *name) {
  WCHAR device[CCHDEVICENAME] = {};
  if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, name, -1, device,
                           CCHDEVICENAME))
    return false;
  for (const auto &d : virtualDevices())
    if (!_wcsicmp(d.DeviceName, device))
      return true;
  Layout active;
  if (readLayout(QDC_ONLY_ACTIVE_PATHS, active)) {
    for (const auto &path : active.paths) {
      DISPLAYCONFIG_SOURCE_DEVICE_NAME source = {};
      if (sourceName(path, source) && !_wcsicmp(source.viewGdiDeviceName, device) &&
          (isVirtual(path, {}) || knownExternalVirtual(path)))
        return true;
    }
  }
  return false;
}

extern "C" int lrd_virtual_status() {
  Layout layout;
  if (!readLayout(QDC_ALL_PATHS, layout))
    return -1;
  const auto devices = virtualDevices();
  const auto activeCount = std::count_if(layout.paths.begin(), layout.paths.end(),
      [](const auto &path) { return (path.flags & DISPLAYCONFIG_PATH_ACTIVE) != 0; });
  int flags = 0;
  for (const auto &path : layout.paths) {
    const bool active = (path.flags & DISPLAYCONFIG_PATH_ACTIVE) != 0;
    if (!active && !path.targetInfo.targetAvailable)
      continue;
    if (isVirtual(path, devices))
      flags |= 1;
    else if (active && activeCount == 1 && knownExternalVirtual(path))
      flags |= 1;
    else if (nonPhysicalOutput(path))
      flags |= active ? 8 : 0;
    else
      flags |= active ? 2 : 4;
  }
  return flags;
}

extern "C" void lrd_vdd_display_counts(unsigned *counts) {
  Layout layout;
  if (!readLayout(QDC_ALL_PATHS, layout)) return;
  const auto devices = virtualDevices();
  counts[0] = static_cast<unsigned>(layout.paths.size());
  counts[1] = static_cast<unsigned>(devices.size());
  for (const auto &path : layout.paths) {
    if (!isVirtual(path, devices)) continue;
    ++counts[2];
    if (path.targetInfo.targetAvailable || (path.flags & DISPLAYCONFIG_PATH_ACTIVE)) ++counts[3];
  }
}

extern "C" void *lrd_vdd_save_layout() {
  auto layout = new Layout;
  if (!readLayout(QDC_ONLY_ACTIVE_PATHS, *layout) || layout->paths.empty()) {
    delete layout;
    return nullptr;
  }
  const auto devices = virtualDevices();
  if (std::any_of(layout->paths.begin(), layout->paths.end(),
                  [&](const auto &path) { return isVirtual(path, devices); }) ||
      std::all_of(layout->paths.begin(), layout->paths.end(), nonPhysicalOutput)) {
    delete layout;
    return nullptr;
  }
  return layout;
}

extern "C" bool lrd_vdd_restore_layout(void *snapshot) {
  if (!snapshot) return true;
  auto savedLayout = static_cast<Layout *>(snapshot);
  Layout now;
  bool restored = true;
  if (readLayout(QDC_ONLY_ACTIVE_PATHS, now)) {
    const auto devices = virtualDevices();
    auto first = std::remove_if(now.paths.begin(), now.paths.end(),
                 [&](const auto &path) { return isVirtual(path, devices); });
    if (first != now.paths.end()) {
      now.paths.erase(first, now.paths.end());
      // Only undo a virtual output added by PnP. Do not undo a user hotplug
      // or apply a saved layout if any original physical target disappeared.
      if (now.paths.size() == savedLayout->paths.size() &&
          std::all_of(now.paths.begin(), now.paths.end(), [&](const auto &path) {
            return !nonPhysicalOutput(path) &&
                   std::any_of(savedLayout->paths.begin(), savedLayout->paths.end(),
                               [&](const auto &old) { return sameTarget(path, old); });
          }))
        restored = apply(*savedLayout);
    }
  }
  delete savedLayout;
  return restored;
}

extern "C" bool lrd_vdd_can_remove() {
  Layout now;
  if (!readLayout(QDC_ONLY_ACTIVE_PATHS, now)) return false;
  const auto devices = virtualDevices();
  bool physical = false;
  for (const auto &path : now.paths) {
    if (isVirtual(path, devices)) return false;
    DISPLAYCONFIG_TARGET_DEVICE_NAME target = {};
    if (!path.targetInfo.targetAvailable || !targetName(path, target) ||
        target.flags.friendlyNameForced || !onHardwareAdapter(path)) continue;
    switch (path.targetInfo.outputTechnology) {
    case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HDMI:
    case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DVI:
    case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_HD15:
    case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EXTERNAL:
    case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_DISPLAYPORT_EMBEDDED:
    case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_LVDS:
    case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_INTERNAL:
    case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EXTERNAL:
    case DISPLAYCONFIG_OUTPUT_TECHNOLOGY_UDI_EMBEDDED:
      physical = true;
      break;
    default:
      break;
    }
  }
  return physical;
}

extern "C" int lrd_virtual_stop() {
  // If this device was already the only active display, undo just the
  // initial mode adjustment. Otherwise CCD restores the previous layout.
  if (!changed)
    return lrd_viewport_reset();
  changed = false;
  Layout current;
  if (!readLayout(QDC_ONLY_ACTIVE_PATHS, current))
    return -1;
  // A local display change or hotplug supersedes our temporary selection.
  if (current.paths.size() != 1 || !sameTarget(current.paths[0], attached))
    return 0;
  monitorPower.restoreStandby();
  // A cable may have been unplugged. Let Windows resolve the last saved
  // configuration for the currently connected devices, without saving it.
  if (!apply(saved) &&
      SetDisplayConfig(0, nullptr, 0, nullptr, SDC_APPLY | SDC_USE_DATABASE_CURRENT) != ERROR_SUCCESS)
    return -1;
  return monitorPower.verifyAfterReconnect() ? 0 : -1;
}

extern "C" int lrd_virtual_start(char *target, size_t capacity,
                                 unsigned width, unsigned height, double,
                                 unsigned maxHz, bool standby) {
  if (changed || !readLayout(QDC_ONLY_ACTIVE_PATHS, saved))
    return -1;
  // Borrow an already active external virtual screen only when it is the
  // whole console. Never attach, enable, or remove another app's driver.
  if (saved.paths.size() == 1 && knownExternalVirtual(saved.paths[0])) {
    DISPLAYCONFIG_SOURCE_DEVICE_NAME source = {};
    return sourceName(saved.paths[0], source) &&
           WideCharToMultiByte(CP_UTF8, 0, source.viewGdiDeviceName, -1, target,
                               static_cast<int>(capacity), nullptr, nullptr) ? 0 : -2;
  }
  Layout candidates;
  if (!readLayout(QDC_ALL_PATHS, candidates))
    return -1;
  if (standby)
    monitorPower.remember();
  const auto devices = virtualDevices();
  for (const auto &path : candidates.paths) {
    if (!(path.flags & DISPLAYCONFIG_PATH_ACTIVE) &&
        !path.targetInfo.targetAvailable)
      continue;
    if (!isVirtual(path, devices))
      continue;
    // One active source moves existing applications onto the virtual
    // primary and keeps newly opened windows in the captured workspace.
    Layout next;
    attached = path;
    attached.flags = DISPLAYCONFIG_PATH_ACTIVE;
    attached.sourceInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    attached.targetInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
    next.paths.push_back(attached);
    if (saved.paths.size() != 1 || !sameTarget(saved.paths[0], attached)) {
      if (!apply(next))
        continue;
      changed = true;
    }
    for (int i = 0; i < 40; ++i) {
      Layout current;
      DISPLAYCONFIG_SOURCE_DEVICE_NAME source = {};
      if (readLayout(QDC_ONLY_ACTIVE_PATHS, current) &&
          current.paths.size() == 1 && sameTarget(current.paths[0], attached) &&
          sourceName(current.paths[0], source) &&
          isVirtual(current.paths[0], virtualDevices()) &&
          WideCharToMultiByte(CP_UTF8, 0, source.viewGdiDeviceName, -1, target,
                              static_cast<int>(capacity), nullptr, nullptr)) {
        // CCD confirms this is the only active path and belongs to MttVDD.
        // Use a tested mode before starting WGC. Old clients and a refused
        // hint retain the existing safe MttVDD startup.
        DEVMODEW initial;
        char selected[128] = {};
        if (readMode(source.viewGdiDeviceName, initial)) {
          if (width && height &&
              (initial.dmPelsWidth != width || initial.dmPelsHeight != height ||
               initial.dmDisplayFrequency < maxHz) &&
              !lrd_viewport_apply(target, width, height, 1, selected,
                                  sizeof(selected), maxHz))
            return 0;
          if (initial.dmPelsWidth < 1024 || initial.dmPelsHeight < 720)
            lrd_viewport_apply(target, 1600, 900, 1, selected,
                               sizeof(selected), maxHz);
        }
        return 0;
      }
      Sleep(50);
    }
    lrd_virtual_stop();
    return -2;
  }
  return -3;
}
