// The GDI mode is temporary. Keep the actual application desktop selected,
// never attach a second display or write display settings to the registry.
#define WIN32_LEAN_AND_MEAN
#include <cmath>
#include <cstring>
#include <windows.h>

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
  if (readMode(owned, now) && sameMode(now, applied) &&
      ChangeDisplaySettingsExW(owned, &original, nullptr, 0, nullptr) !=
          DISP_CHANGE_SUCCESSFUL)
    return -1;
  owned[0] = 0;
  return 0;
}

extern "C" int lrd_viewport_apply(const char *name, unsigned width,
                                  unsigned height, double, char *target,
                                  size_t length) {
  WCHAR device[CCHDEVICENAME] = {};
  DEVMODEW now;
  if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, name, -1, device,
                           CCHDEVICENAME) ||
      !readMode(device, now) || strlen(name) >= length)
    return -1;
  if (owned[0] && (wcscmp(owned, device) || !sameMode(now, applied))) {
    // Do not restore or override a newly selected local layout.
    if (!wcscmp(owned, device))
      owned[0] = 0;
    return -2;
  }
  if (!owned[0])
    original = now;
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
  double score = 0.;
  if (ChangeDisplaySettingsExW(device, &best, nullptr, CDS_TEST, nullptr) !=
      DISP_CHANGE_SUCCESSFUL) {
    best = {};
    score = 1e30;
  }
  // Prefer the right aspect and penalize undersized modes more heavily:
  // Windows still applies its desktop DPI after the mode switch.
  for (DWORD i = 0; score > 0; ++i) {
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
    if (cost >= score ||
        ChangeDisplaySettingsExW(device, &mode, nullptr, CDS_TEST, nullptr) !=
            DISP_CHANGE_SUCCESSFUL)
      continue;
    best = mode;
    score = cost;
  }
  if (!best.dmSize)
    return -3;
  if (best.dmPelsWidth != now.dmPelsWidth ||
      best.dmPelsHeight != now.dmPelsHeight ||
      best.dmDisplayOrientation != now.dmDisplayOrientation) {
    if (ChangeDisplaySettingsExW(device, &best, nullptr, CDS_FULLSCREEN,
                                 nullptr) != DISP_CHANGE_SUCCESSFUL)
      return -3;
    wcscpy_s(owned, device);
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
