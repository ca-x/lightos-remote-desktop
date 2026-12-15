#define WIN32_LEAN_AND_MEAN
#include <cstdint>
#include <cwchar>
#include <windows.h>

#include <vector>

// A detached indirect display may reject ChangeDisplaySettingsEx. Use CCD to
// extend only the requested adapter, preserving every active source and mode.
static bool attachIndirect(const wchar_t *deviceName) {
  UINT32 n = 0, m = 0;
  if (GetDisplayConfigBufferSizes(QDC_ALL_PATHS, &n, &m) != ERROR_SUCCESS ||
      n > 4096 || m > 8192)
    return false;
  std::vector<DISPLAYCONFIG_PATH_INFO> paths(n), active;
  std::vector<DISPLAYCONFIG_MODE_INFO> modes(m);
  if (QueryDisplayConfig(QDC_ALL_PATHS, &n, paths.data(), &m, modes.data(),
                         nullptr) != ERROR_SUCCESS)
    return false;
  DISPLAYCONFIG_PATH_INFO *added = nullptr;
  for (UINT32 i = 0; i < n; ++i) {
    auto &path = paths[i];
    if (path.flags & DISPLAYCONFIG_PATH_ACTIVE) {
      active.push_back(path);
      continue;
    }
    if (!path.targetInfo.targetAvailable)
      continue;
    DISPLAYCONFIG_SOURCE_DEVICE_NAME source = {};
    source.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
    source.header.size = sizeof(source);
    source.header.id = path.sourceInfo.id;
    source.header.adapterId = path.sourceInfo.adapterId;
    if (DisplayConfigGetDeviceInfo(&source.header) == ERROR_SUCCESS &&
        !wcscmp(source.viewGdiDeviceName, deviceName)) {
      added = &path;
    }
  }
  if (!added || active.empty())
    return false;
  added->sourceInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
  added->targetInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
  added->flags = DISPLAYCONFIG_PATH_ACTIVE;
  active.push_back(*added);
  UINT32 flags = SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES;
  if (SetDisplayConfig((UINT32)active.size(), active.data(), m, modes.data(),
                       flags | SDC_VALIDATE) != ERROR_SUCCESS)
    return false;
  return SetDisplayConfig((UINT32)active.size(), active.data(), m, modes.data(),
                          flags | SDC_APPLY) == ERROR_SUCCESS;
}

// Only attach the signed MttVDD adapter. Never change the primary monitor or a
// third-party display. An attached adapter owned by the user remains attached.
static WCHAR owned[32] = {};
extern "C" int lrd_extended(int action, char *name, size_t capacity) {
  DISPLAY_DEVICEW d = {};
  d.cb = sizeof(d);
  for (DWORD i = 0; EnumDisplayDevicesW(nullptr, i, &d, 0); i++) {
    if (!wcsstr(d.DeviceString, L"Virtual Display Driver") &&
        !wcsstr(d.DeviceString, L"MttVDD"))
      continue;
    if (wcsstr(d.DeviceID, L"PCI\\") ||
        (d.StateFlags & DISPLAY_DEVICE_MIRRORING_DRIVER))
      continue;
    bool attached = (d.StateFlags & DISPLAY_DEVICE_ATTACHED_TO_DESKTOP) != 0;
    bool ours = owned[0] && !wcscmp(owned, d.DeviceName);
    if (action == 2) {
      if (!ours)
        continue;
      if (d.StateFlags & DISPLAY_DEVICE_PRIMARY_DEVICE)
        return -3;
      DEVMODEW dm = {};
      dm.dmSize = sizeof(dm);
      dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
      if (attached &&
          ChangeDisplaySettingsExW(d.DeviceName, &dm, nullptr, 0, nullptr) !=
              DISP_CHANGE_SUCCESSFUL)
        return -2;
      owned[0] = 0;
      return 0;
    }
    if (!attached && action == 1) {
      DEVMODEW dm = {};
      dm.dmSize = sizeof(dm);
      if (!EnumDisplaySettingsW(d.DeviceName, ENUM_REGISTRY_SETTINGS, &dm))
        return -2;
      dm.dmFields = DM_POSITION | DM_PELSWIDTH | DM_PELSHEIGHT;
      dm.dmPosition.x = GetSystemMetrics(SM_XVIRTUALSCREEN) +
                        GetSystemMetrics(SM_CXVIRTUALSCREEN);
      dm.dmPosition.y = 0;
      if (!dm.dmPelsWidth || !dm.dmPelsHeight) {
        dm.dmPelsWidth = 1920;
        dm.dmPelsHeight = 1080;
      }
      if (ChangeDisplaySettingsExW(d.DeviceName, &dm, nullptr, 0, nullptr) !=
              DISP_CHANGE_SUCCESSFUL &&
          !attachIndirect(d.DeviceName))
        return -2;
      wcscpy_s(owned, d.DeviceName);
      ours = attached = true;
    }
    if (!attached)
      return 0;
    if (!WideCharToMultiByte(CP_UTF8, 0, d.DeviceName, -1, name, (int)capacity,
                             nullptr, nullptr))
      return -2;
    return ours ? 1 : 2;
  }
  return -1;
}
