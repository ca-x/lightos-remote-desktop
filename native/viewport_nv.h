// Optional NVIDIA display scaling for Windows. V1 ABI and entry point IDs:
// https://github.com/NVIDIA/nvapi/blob/main/nvapi.h
// https://github.com/NVIDIA/nvapi/blob/main/nvapi_interface.h
// No SDK DLL is distributed. Only the driver in System32 may supply this API.
#pragma once

namespace {
class DisplayTrial {
  // Pass the driver's current scan-out timing through unchanged. Never
  // synthesize a pixel clock, refresh rate or porch from a browser request.
  struct Timing {
    unsigned short horizontal, horizontalData[5], vertical, verticalData[5];
    unsigned short interlaced;
    unsigned clock;
    unsigned extra[16];
  };
  struct Query {
    unsigned version, width, height;
    float rate;
    unsigned flags[3], type;
  };
  struct Surface {
    unsigned version, width, height, depth, format;
    float left, top, right, bottom, ratioX, ratioY;
    Timing timing;
    unsigned flags;
  };
  static_assert(sizeof(Query) == 32 && sizeof(Timing) == 96 &&
                sizeof(Surface) == 144 && offsetof(Surface, timing) == 44,
                "NVAPI V1 display ABI");
  using Init = int(__cdecl *)();
  using Find = int(__cdecl *)(const char *, unsigned *);
  using Get = int(__cdecl *)(unsigned, Query *, Timing *);
  using Try = int(__cdecl *)(unsigned *, unsigned, Surface *);
  using Revert = int(__cdecl *)(unsigned *, unsigned);
  HMODULE module = nullptr;
  Find find = nullptr;
  Get get = nullptr;
  Try attempt = nullptr;
  Revert revert = nullptr;
  Init unload = nullptr;
  unsigned display = 0;
  bool tried = false;

  bool initialize() {
    if (tried)
      return unload != nullptr;
    tried = true;
    module = LoadLibraryExW(L"nvapi64.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!module)
      return false;
    auto entry = reinterpret_cast<void *(__cdecl *)(unsigned)>(
        GetProcAddress(module, "nvapi_QueryInterface"));
    if (!entry)
      return false;
    auto start = reinterpret_cast<Init>(entry(0x0150e828));
    auto stop = reinterpret_cast<Init>(entry(0xd22bdd7e));
    find = reinterpret_cast<Find>(entry(0xae457190));
    get = reinterpret_cast<Get>(entry(0x175167e9));
    attempt = reinterpret_cast<Try>(entry(0x1f7db630));
    revert = reinterpret_cast<Revert>(entry(0xcbbd40f0));
    if (!start || !stop || !find || !get || !attempt || !revert || start())
      return false;
    unload = stop;
    return true;
  }

public:
  ~DisplayTrial() {
    if (unload)
      unload();
    if (module)
      FreeLibrary(module);
  }
  bool active() const { return display != 0; }
  void disown() { display = 0; }
  bool reset() {
    if (!active())
      return true;
    bool ok = revert(&display, 1) == 0;
    if (ok)
      disown();
    return ok;
  }

  bool set(const char *name, unsigned width, unsigned height, DEVMODEW &mode) {
    if (!initialize())
      return false;
    unsigned id = 0;
    if (find(name, &id) || !id || (active() && display != id))
      return false;
    Surface s = {};
    Query q = {};
    q.version = sizeof(q) | (1u << 16); // NV_TIMING_OVERRIDE_CURRENT = 0
    if (get(id, &q, &s.timing) || !s.timing.clock || s.timing.interlaced ||
        !s.timing.horizontal || !s.timing.vertical)
      return false;
    // Some GPUs refuse a source larger than the active output. Keep the
    // aspect ratio when constraining both axes to the same pixel budget.
    const double factor = (std::min)(
        1., (std::min)(double(s.timing.horizontal) / width,
                       double(s.timing.vertical) / height));
    s.width = unsigned(std::round(width * factor / 2)) * 2;
    s.height = unsigned(std::round(height * factor / 2)) * 2;
    if (s.width < 640 || s.height < 480 || s.width > s.timing.horizontal ||
        s.height > s.timing.vertical)
      return false;
    s.version = sizeof(s) | (1u << 16);
    s.depth = mode.dmBitsPerPel;
    s.right = s.bottom = s.ratioX = s.ratioY = 1.f;
    if (mode.dmPelsWidth != s.width || mode.dmPelsHeight != s.height) {
      if (attempt(&id, 1, &s))
        return false;
      display = id;
    }
    mode.dmPelsWidth = s.width;
    mode.dmPelsHeight = s.height;
    return true;
  }
};
} // namespace
