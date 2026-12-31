// DirectX NVENC is a separate path from third-party Windows MFTs. Use the
// video driver installed on the PC. No CUDA runtime or codec DLL is shipped.
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include "nvEncodeAPI.h"
#include <algorithm>
#include <array>
#include <d3d11_1.h>
#include <new>
#include <windows.h>
#include <wrl/client.h>
using Microsoft::WRL::ComPtr;
#define NV(call)                                                               \
  do {                                                                         \
    auto result_ = (call);                                                     \
    if (result_ != NV_ENC_SUCCESS)                                             \
      return MAKE_HRESULT(SEVERITY_ERROR, FACILITY_ITF, result_);              \
  } while (false)
#define DX(call)                                                               \
  do {                                                                         \
    HRESULT result_ = (call);                                                  \
    if (FAILED(result_))                                                       \
      return result_;                                                          \
  } while (false)
#include "nvidia_scale.h"
namespace {
struct Nvidia {
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> gpu;
  ComPtr<ID3D11Texture2D> texture;
  DesktopScaler scaler;
  NV_ENCODE_API_FUNCTION_LIST api = {};
  NV_ENC_INITIALIZE_PARAMS init = {};
  NV_ENC_CONFIG config = {};
  NV_ENC_REGISTERED_PTR resource = nullptr;
  // Allocate only the input formats actually submitted to this encoder.
  ComPtr<ID3D11Texture2D> bgraTexture;
  NV_ENC_REGISTERED_PTR bgraResource = nullptr;
  bool directRejected = false;
  NV_ENC_OUTPUT_PTR bitstream = nullptr;
  NV_ENC_INPUT_PTR mapped = nullptr;
  void *encoder = nullptr;
  uint64_t seq = 0;
  bool packed = false;
  bool forceKey = false;
  bool customVbv = false;

  void setRate(UINT bps) {
    auto &rc = config.rcParams;
    rc.averageBitRate = rc.maxBitRate = bps;
    if (customVbv) {
      // The driver default lets a periodic IDR consume hundreds of ms of
      // link capacity. Allow 50 ms of CBR burst (at least one picture for
      // low frame rates). Keep the same time bound after a bitrate change.
      const UINT picturesPerSecond = std::clamp(init.frameRateNum, 1u, 20u);
      rc.vbvBufferSize = rc.vbvInitialDelay = bps / picturesPerSecond;
    }
  }

  HRESULT start(UINT w, UINT h, UINT fps, UINT bps, bool hevc) {
    static HMODULE library = LoadLibraryExW(L"nvEncodeAPI64.dll", nullptr,
                                            LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!library)
      return HRESULT_FROM_WIN32(ERROR_MOD_NOT_FOUND);
    auto create = reinterpret_cast<decltype(&NvEncodeAPICreateInstance)>(
        GetProcAddress(library, "NvEncodeAPICreateInstance"));
    if (!create)
      return E_NOINTERFACE;
    api.version = NV_ENCODE_API_FUNCTION_LIST_VER;
    NV(create(&api));
    ComPtr<IDXGIFactory1> factory;
    DX(CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
    for (UINT i = 0;; ++i) {
      ComPtr<IDXGIAdapter1> adapter;
      if (FAILED(factory->EnumAdapters1(i, &adapter)))
        return DXGI_ERROR_NOT_FOUND;
      DXGI_ADAPTER_DESC1 desc = {};
      DX(adapter->GetDesc1(&desc));
      if (desc.VendorId != 0x10de || (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE))
        continue;
      DX(D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr, 0,
                           nullptr, 0, D3D11_SDK_VERSION, &device, nullptr,
                           &gpu));
      break;
    }
    NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS open = {};
    open.version = NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER;
    open.apiVersion = NVENCAPI_VERSION;
    open.device = device.Get();
    open.deviceType = NV_ENC_DEVICE_TYPE_DIRECTX;
    NV(api.nvEncOpenEncodeSessionEx(&open, &encoder));
    init.version = NV_ENC_INITIALIZE_PARAMS_VER;
    init.encodeGUID = hevc ? NV_ENC_CODEC_HEVC_GUID : NV_ENC_CODEC_H264_GUID;
    init.presetGUID = NV_ENC_PRESET_P3_GUID;
    init.tuningInfo = NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;
    NV_ENC_PRESET_CONFIG preset = {};
    preset.version = NV_ENC_PRESET_CONFIG_VER;
    preset.presetCfg.version = NV_ENC_CONFIG_VER;
    NV(api.nvEncGetEncodePresetConfigEx(
        encoder, init.encodeGUID, init.presetGUID, init.tuningInfo, &preset));
    config = preset.presetCfg;
    config.profileGUID = hevc ? NV_ENC_HEVC_PROFILE_MAIN_GUID
                              : NV_ENC_H264_PROFILE_BASELINE_GUID;
    config.frameIntervalP = 1;
    config.gopLength = fps * 5;
    config.rcParams.enableLookahead = 0;
    config.rcParams.rateControlMode = NV_ENC_PARAMS_RC_CBR;
    NV_ENC_CAPS_PARAM caps = {};
    caps.version = NV_ENC_CAPS_PARAM_VER;
    caps.capsToQuery = NV_ENC_CAPS_SUPPORT_CUSTOM_VBV_BUF_SIZE;
    int supported = 0;
    customVbv = api.nvEncGetEncodeCaps(encoder, init.encodeGUID, &caps,
                                       &supported) == NV_ENC_SUCCESS &&
                supported != 0;
    init.frameRateNum = fps;
    init.frameRateDen = 1;
    setRate(bps);
    if (hevc) {
      config.encodeCodecConfig.hevcConfig.repeatSPSPPS = 1;
      config.encodeCodecConfig.hevcConfig.idrPeriod = config.gopLength;
    } else {
      // One IDR can be the entire stream on a static desktop. Signal the
      // actual zero reorder depth so a decoder need not buffer more frames.
      config.rcParams.zeroReorderDelay = 1;
      config.encodeCodecConfig.h264Config.h264VUIParameters.bitstreamRestrictionFlag = 1;
      config.encodeCodecConfig.h264Config.repeatSPSPPS = 1;
      config.encodeCodecConfig.h264Config.idrPeriod = config.gopLength;
      config.encodeCodecConfig.h264Config.entropyCodingMode =
          NV_ENC_H264_ENTROPY_CODING_MODE_CAVLC;
    }
    init.encodeConfig = &config;
    init.enablePTD = 1;
    init.encodeWidth = init.darWidth = w;
    init.encodeHeight = init.darHeight = h;
    NV(api.nvEncInitializeEncoder(encoder, &init));
    NV_ENC_CREATE_BITSTREAM_BUFFER bs = {};
    bs.version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER;
    NV(api.nvEncCreateBitstreamBuffer(encoder, &bs));
    bitstream = bs.bitstreamBuffer;
    return S_OK;
  }
  HRESULT registerInput(ID3D11Texture2D *input, bool bgra,
                        NV_ENC_REGISTERED_PTR &registered) {
    NV_ENC_REGISTER_RESOURCE reg = {};
    reg.version = NV_ENC_REGISTER_RESOURCE_VER;
    reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
    reg.resourceToRegister = input;
    reg.width = init.encodeWidth;
    reg.height = init.encodeHeight;
    reg.bufferFormat = !packed ? NV_ENC_BUFFER_FORMAT_NV12
                               : bgra ? NV_ENC_BUFFER_FORMAT_ARGB
                                      : NV_ENC_BUFFER_FORMAT_ABGR;
    NV(api.nvEncRegisterResource(encoder, &reg));
    registered = reg.registeredResource;
    return S_OK;
  }

  // Allocate a private input only for scaling, CPU frames, or a driver
  // that cannot register the original shared texture.
  HRESULT ensureInput(bool bgra) {
    auto &registered = bgra ? bgraResource : resource;
    if (registered)
      return S_OK;
    D3D11_TEXTURE2D_DESC tex = {};
    tex.Width = init.encodeWidth;
    tex.Height = init.encodeHeight;
    tex.Format = bgra ? DXGI_FORMAT_B8G8R8A8_UNORM
                      : packed ? DXGI_FORMAT_R8G8B8A8_UNORM : DXGI_FORMAT_NV12;
    tex.ArraySize = tex.MipLevels = tex.SampleDesc.Count = 1;
    if (packed)
      tex.BindFlags = D3D11_BIND_RENDER_TARGET;
    ComPtr<ID3D11Texture2D> input;
    DX(device->CreateTexture2D(&tex, nullptr, &input));
    DX(registerInput(input.Get(), bgra, registered));
    (bgra ? bgraTexture : texture) = input;
    return S_OK;
  }
  // Each slot belongs to this worker/device. Hold D3D references, not NT
  // handles. The producer retains the frame through the reply and the
  // keyed mutex protects GPU access even when the import is reused.
  struct Imported {
    ComPtr<ID3D11Texture2D> texture;
    ComPtr<IDXGIKeyedMutex> mutex;
    ComPtr<ID3D11ShaderResourceView> view;
    NV_ENC_REGISTERED_PTR registered = nullptr;
    D3D11_TEXTURE2D_DESC desc = {};
  };
  std::array<Imported, 3> imports;
  HRESULT mapInput(NV_ENC_REGISTERED_PTR registered,
                   NV_ENC_MAP_INPUT_RESOURCE &map) {
    map = {};
    map.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
    map.registeredResource = registered;
    NV(api.nvEncMapInputResource(encoder, &map));
    mapped = map.mappedResource;
    return S_OK;
  }

  HRESULT mapShared(Imported &slot, bool bgra, NV_ENC_MAP_INPUT_RESOURCE &map) {
    if (!slot.registered)
      DX(registerInput(slot.texture.Get(), bgra, slot.registered));
    return mapInput(slot.registered, map);
  }

  HRESULT encodeTexture(HANDLE handle, UINT index, UINT bps, BYTE *out,
                        UINT capacity, UINT *written) {
    if (!packed || index >= imports.size())
      return E_INVALIDARG;
    auto &slot = imports[index];
    if (handle) {
      if (slot.registered)
        NV(api.nvEncUnregisterResource(encoder, slot.registered));
      slot = {};
      ComPtr<ID3D11Device1> sharedDevice;
      DX(device.As(&sharedDevice));
      DX(sharedDevice->OpenSharedResource1(handle, IID_PPV_ARGS(&slot.texture)));
      slot.texture->GetDesc(&slot.desc);
      const auto &d = slot.desc;
      if (d.Width < init.encodeWidth || d.Height < init.encodeHeight ||
          d.Width > 3840 || d.Height > 3840 || d.Width * d.Height > 3840 * 2160 ||
          (d.Format != DXGI_FORMAT_R8G8B8A8_UNORM &&
           d.Format != DXGI_FORMAT_B8G8R8A8_UNORM) || d.ArraySize != 1 ||
          d.MipLevels != 1 || d.SampleDesc.Count != 1)
        return E_INVALIDARG;
      DX(slot.texture.As(&slot.mutex));
    }
    if (!slot.mutex)
      return E_INVALIDARG;
    const auto &source = slot.texture;
    const auto &mutex = slot.mutex;
    const auto &desc = slot.desc;
    if (desc.Width != init.encodeWidth || desc.Height != init.encodeHeight) {
      // Sampling a BGRA or RGBA view always returns logical RGBA components.
      DX(ensureInput(false));
      if (!slot.view)
        DX(device->CreateShaderResourceView(source.Get(), nullptr, &slot.view));
      DX(scaler.scale(device.Get(), gpu.Get(), slot.view.Get(), texture.Get(),
                      mutex.Get()));
      return encode(nullptr, bps, out, capacity, written);
    }
    DX(reconfigure(bps));
    const bool bgra = desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM;
    NV_ENC_MAP_INPUT_RESOURCE map = {};
    if (mutex->AcquireSync(0, 30) != S_OK)
      return DXGI_ERROR_WAIT_TIMEOUT;
    // The producer may not reuse this surface until NVENC has finished
    // reading it. Always release the mutex, including on driver errors.
    if (!directRejected && SUCCEEDED(mapShared(slot, bgra, map))) {
      const HRESULT result = encodeMapped(map, out, capacity, written);
      DX(mutex->ReleaseSync(0));
      return result;
    }
    // Only retry before picture submission. Some drivers accept a D3D11
    // import but require a local texture for the encoder itself.
    directRejected = true;
    const HRESULT prepared = ensureInput(bgra);
    if (SUCCEEDED(prepared))
      gpu->CopyResource(bgra ? bgraTexture.Get() : texture.Get(), source.Get());
    DX(mutex->ReleaseSync(0));
    DX(prepared);
    DX(device->GetDeviceRemovedReason());
    DX(mapInput(bgra ? bgraResource : resource, map));
    return encodeMapped(map, out, capacity, written);
  }

  HRESULT reconfigure(UINT bps) {
    if (bps != config.rcParams.averageBitRate) {
      setRate(bps);
      NV_ENC_RECONFIGURE_PARAMS change = {};
      change.version = NV_ENC_RECONFIGURE_PARAMS_VER;
      change.reInitEncodeParams = init;
      NV(api.nvEncReconfigureEncoder(encoder, &change));
    }
    return S_OK;
  }

  HRESULT encode(const BYTE *pixels, UINT bps, BYTE *out, UINT capacity,
                 UINT *written) {
    DX(reconfigure(bps));
    if (pixels) {
      DX(ensureInput(false));
      gpu->UpdateSubresource(texture.Get(), 0, nullptr, pixels,
                             init.encodeWidth * (packed ? 4 : 1), 0);
    }
    NV_ENC_MAP_INPUT_RESOURCE map = {};
    DX(mapInput(resource, map));
    return encodeMapped(map, out, capacity, written);
  }

  HRESULT encodeMapped(const NV_ENC_MAP_INPUT_RESOURCE &map, BYTE *out,
                       UINT capacity, UINT *written) {
    const HRESULT result = submit(map.mappedBufferFmt, out, capacity, written);
    NV(api.nvEncUnmapInputResource(encoder, mapped));
    mapped = nullptr;
    return result;
  }

  HRESULT submit(NV_ENC_BUFFER_FORMAT format, BYTE *out, UINT capacity,
                 UINT *written) {
    NV_ENC_PIC_PARAMS pic = {};
    pic.version = NV_ENC_PIC_PARAMS_VER;
    pic.inputWidth = init.encodeWidth;
    pic.inputHeight = init.encodeHeight;
    pic.inputBuffer = mapped;
    pic.bufferFmt = format;
    pic.outputBitstream = bitstream;
    pic.pictureStruct = NV_ENC_PIC_STRUCT_FRAME;
    pic.inputTimeStamp = seq;
    if (!seq++ || forceKey)
      pic.encodePicFlags =
          NV_ENC_PIC_FLAG_FORCEIDR | NV_ENC_PIC_FLAG_OUTPUT_SPSPPS;
    NV(api.nvEncEncodePicture(encoder, &pic));
    forceKey = false;
    NV_ENC_LOCK_BITSTREAM lock = {};
    lock.version = NV_ENC_LOCK_BITSTREAM_VER;
    lock.outputBitstream = bitstream;
    NV(api.nvEncLockBitstream(encoder, &lock));
    if (lock.bitstreamSizeInBytes <= capacity) {
      memcpy(out, lock.bitstreamBufferPtr, lock.bitstreamSizeInBytes);
      *written = lock.bitstreamSizeInBytes;
    }
    NV(api.nvEncUnlockBitstream(encoder, bitstream));
    return *written ? S_OK : E_FAIL;
  }
  ~Nvidia() {
    if (!encoder)
      return;
    if (mapped)
      api.nvEncUnmapInputResource(encoder, mapped);
    for (auto &slot : imports)
      if (slot.registered)
        api.nvEncUnregisterResource(encoder, slot.registered);
    if (bgraResource)
      api.nvEncUnregisterResource(encoder, bgraResource);
    if (resource)
      api.nvEncUnregisterResource(encoder, resource);
    if (bitstream)
      api.nvEncDestroyBitstreamBuffer(encoder, bitstream);
    api.nvEncDestroyEncoder(encoder);
  }
};
} // namespace
extern "C" void lrd_nv_force_key(void *e) {
  static_cast<Nvidia *>(e)->forceKey = true;
}
extern "C" void lrd_nv_release(void *e) { delete static_cast<Nvidia *>(e); }
extern "C" void *lrd_nv_create(bool packed, UINT w, UINT h, UINT fps, UINT rate, bool hevc,
                               HRESULT *hr) {
  auto e = new (std::nothrow) Nvidia;
  if (!e) {
    *hr = E_OUTOFMEMORY;
    return nullptr;
  }
  e->packed = packed;
  *hr = e->start(w, h, fps, rate, hevc);
  if (FAILED(*hr)) {
    delete e;
    return nullptr;
  }
  return e;
}
extern "C" HRESULT lrd_nv_encode(void *e, const BYTE *pixels, UINT bps,
                                 BYTE *out, UINT capacity, UINT *written) {
  return static_cast<Nvidia *>(e)->encode(pixels, bps, out, capacity, written);
}
extern "C" HRESULT lrd_nv_encode_texture(void *e, HANDLE handle, UINT index, UINT bps,
                                         BYTE *out, UINT capacity, UINT *written) {
  auto encoder = static_cast<Nvidia *>(e);
  return encoder->encodeTexture(handle, index, bps, out, capacity, written);
}
