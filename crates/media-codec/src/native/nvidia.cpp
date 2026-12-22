// DirectX NVENC is a separate path from third-party Windows MFTs. Use the
// video driver installed on the PC. No CUDA runtime or codec DLL is shipped.
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include "nvEncodeAPI.h"
#include <algorithm>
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
  // Desktop Duplication normally returns BGRA. Allocate its input only if
  // actually used. Keep the ordinary RGBA input for CPU fallbacks.
  ComPtr<ID3D11Texture2D> bgraTexture;
  NV_ENC_REGISTERED_PTR bgraResource = nullptr;
  bool bgraFrame = false;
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
    D3D11_TEXTURE2D_DESC tex = {};
    tex.Width = w;
    tex.Height = h;
    tex.Format = packed ? DXGI_FORMAT_R8G8B8A8_UNORM : DXGI_FORMAT_NV12;
    tex.ArraySize = tex.MipLevels = tex.SampleDesc.Count = 1;
    if (packed)
      tex.BindFlags = D3D11_BIND_RENDER_TARGET;
    DX(device->CreateTexture2D(&tex, nullptr, &texture));
    NV_ENC_REGISTER_RESOURCE reg = {};
    reg.version = NV_ENC_REGISTER_RESOURCE_VER;
    reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
    reg.resourceToRegister = texture.Get();
    reg.width = w;
    reg.height = h;
    reg.bufferFormat = packed ? NV_ENC_BUFFER_FORMAT_ABGR : NV_ENC_BUFFER_FORMAT_NV12;
    NV(api.nvEncRegisterResource(encoder, &reg));
    resource = reg.registeredResource;
    NV_ENC_CREATE_BITSTREAM_BUFFER bs = {};
    bs.version = NV_ENC_CREATE_BITSTREAM_BUFFER_VER;
    NV(api.nvEncCreateBitstreamBuffer(encoder, &bs));
    bitstream = bs.bitstreamBuffer;
    return S_OK;
  }
  // The private worker may receive a duplicated read-only NT handle instead
  // of a CPU image. Copy into the NVENC-registered texture on its own device.
  HRESULT loadTexture(HANDLE handle) {
    if (!packed || !handle)
      return E_INVALIDARG;
    ComPtr<ID3D11Device1> sharedDevice;
    ComPtr<ID3D11Texture2D> source;
    ComPtr<IDXGIKeyedMutex> mutex;
    DX(device.As(&sharedDevice));
    DX(sharedDevice->OpenSharedResource1(handle, IID_PPV_ARGS(&source)));
    D3D11_TEXTURE2D_DESC desc = {};
    source->GetDesc(&desc);
    if (desc.Width < init.encodeWidth || desc.Height < init.encodeHeight ||
        desc.Width > 3840 || desc.Height > 3840 || desc.Width * desc.Height > 3840 * 2160 ||
        (desc.Format != DXGI_FORMAT_R8G8B8A8_UNORM &&
         desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM) || desc.ArraySize != 1 ||
        desc.MipLevels != 1 || desc.SampleDesc.Count != 1)
      return E_INVALIDARG;
    DX(source.As(&mutex));
    if (desc.Width != init.encodeWidth || desc.Height != init.encodeHeight) {
      // Sampling a BGRA or RGBA view always returns logical RGBA components.
      bgraFrame = false;
      return scaler.scale(device.Get(), gpu.Get(), source.Get(), texture.Get(),
                          mutex.Get());
    }
    bgraFrame = desc.Format == DXGI_FORMAT_B8G8R8A8_UNORM;
    if (bgraFrame && !bgraResource) {
      ComPtr<ID3D11Texture2D> input;
      D3D11_TEXTURE2D_DESC target = {};
      texture->GetDesc(&target);
      target.Format = desc.Format;
      DX(device->CreateTexture2D(&target, nullptr, &input));
      NV_ENC_REGISTER_RESOURCE reg = {};
      reg.version = NV_ENC_REGISTER_RESOURCE_VER;
      reg.resourceType = NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX;
      reg.resourceToRegister = input.Get();
      reg.width = target.Width;
      reg.height = target.Height;
      reg.bufferFormat = NV_ENC_BUFFER_FORMAT_ARGB;
      NV(api.nvEncRegisterResource(encoder, &reg));
      bgraResource = reg.registeredResource;
      bgraTexture = input;
    }
    if (mutex->AcquireSync(0, 30) != S_OK)
      return DXGI_ERROR_WAIT_TIMEOUT;
    gpu->CopyResource(bgraFrame ? bgraTexture.Get() : texture.Get(), source.Get());
    DX(mutex->ReleaseSync(0));
    return device->GetDeviceRemovedReason();
  }

  HRESULT encode(const BYTE *pixels, UINT bps, BYTE *out, UINT capacity,
                 UINT *written) {
    if (bps != config.rcParams.averageBitRate) {
      setRate(bps);
      NV_ENC_RECONFIGURE_PARAMS change = {};
      change.version = NV_ENC_RECONFIGURE_PARAMS_VER;
      change.reInitEncodeParams = init;
      NV(api.nvEncReconfigureEncoder(encoder, &change));
    }
    if (pixels)
      gpu->UpdateSubresource(texture.Get(), 0, nullptr, pixels,
                             init.encodeWidth * (packed ? 4 : 1), 0);
    NV_ENC_MAP_INPUT_RESOURCE map = {};
    map.version = NV_ENC_MAP_INPUT_RESOURCE_VER;
    map.registeredResource = !pixels && bgraFrame ? bgraResource : resource;
    NV(api.nvEncMapInputResource(encoder, &map));
    mapped = map.mappedResource;
    NV_ENC_PIC_PARAMS pic = {};
    pic.version = NV_ENC_PIC_PARAMS_VER;
    pic.inputWidth = init.encodeWidth;
    pic.inputHeight = init.encodeHeight;
    pic.inputBuffer = mapped;
    pic.bufferFmt = map.mappedBufferFmt;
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
    NV(api.nvEncUnmapInputResource(encoder, mapped));
    mapped = nullptr;
    return *written ? S_OK : E_FAIL;
  }
  ~Nvidia() {
    if (!encoder)
      return;
    if (mapped)
      api.nvEncUnmapInputResource(encoder, mapped);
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
extern "C" HRESULT lrd_nv_encode_texture(void *e, HANDLE handle, UINT bps,
                                         BYTE *out, UINT capacity, UINT *written) {
  auto encoder = static_cast<Nvidia *>(e);
  DX(encoder->loadTexture(handle));
  return encoder->encode(nullptr, bps, out, capacity, written);
}
