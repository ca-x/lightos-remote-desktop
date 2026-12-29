// One asynchronous hardware MFT per encoder thread. Keep MF optional on Windows
// N.
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
// clang-format off
#include <windows.h>
#include <d3d11.h>
#include <d3d10.h>
#include <codecapi.h>
#include <icodecapi.h>
#include <mfapi.h>
#include <mferror.h>
#include <mfidl.h>
#include <mftransform.h>
#include <new>
#include <wrl/client.h>
#include <wrl/implements.h>
// clang-format on
using Microsoft::WRL::ComPtr;
#define CHECK(expr)                                                            \
  do {                                                                         \
    HRESULT result_ = (expr);                                                  \
    if (FAILED(result_))                                                       \
      return result_;                                                          \
  } while (false)

// One pending request per transform. A delayed callback owns its result and
// signal independently of the encoder, even if the caller has timed out.
class TransformEvent final
    : public Microsoft::WRL::RuntimeClass<
          Microsoft::WRL::RuntimeClassFlags<Microsoft::WRL::ClassicCom>,
          IMFAsyncCallback> {
  HANDLE signal = CreateEventW(nullptr, FALSE, FALSE, nullptr);
  ComPtr<IMFMediaEvent> received;
  HRESULT status = E_PENDING;
  // Touched only by the encoder thread. A timed-out request remains owned
  // by the source until shutdown. Never consume a late event as the next one.
  bool outstanding = false;

public:
  ~TransformEvent() {
    if (signal)
      CloseHandle(signal);
  }
  STDMETHODIMP GetParameters(DWORD *, DWORD *) override { return E_NOTIMPL; }
  STDMETHODIMP Invoke(IMFAsyncResult *result) override {
    ComPtr<IMFMediaEventGenerator> source;
    IUnknown *state = result ? result->GetStateNoAddRef() : nullptr;
    HRESULT hr =
        state ? state->QueryInterface(IID_PPV_ARGS(&source)) : E_POINTER;
    status = FAILED(hr) ? hr : source->EndGetEvent(result, &received);
    SetEvent(signal);
    return S_OK;
  }
  HRESULT next(IMFMediaEventGenerator *source, DWORD timeout,
               ComPtr<IMFMediaEvent> &event) {
    if (!signal)
      return E_OUTOFMEMORY;
    if (outstanding)
      return HRESULT_FROM_WIN32(WAIT_TIMEOUT);
    CHECK(source->BeginGetEvent(this, source));
    outstanding = true;
    DWORD result = WaitForSingleObject(signal, timeout);
    if (result != WAIT_OBJECT_0)
      return HRESULT_FROM_WIN32(result == WAIT_TIMEOUT ? WAIT_TIMEOUT
                                                       : GetLastError());
    outstanding = false;
    CHECK(status);
    event.Swap(received);
    return event ? S_OK : E_UNEXPECTED;
  }
};

struct Encoder {
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> gpu;
  ComPtr<IMFDXGIDeviceManager> manager;
  ComPtr<IMFVideoSampleAllocatorEx> pool;
  ComPtr<IMFActivate> provider;
  ComPtr<IMFTransform> transform;
  ComPtr<IMFMediaType> outputType;
  ComPtr<IMFMediaEventGenerator> events;
  ComPtr<TransformEvent> pending;
  ComPtr<ICodecAPI> controls;
  UINT w, h, fps, rate;
  LONGLONG pts = 0;
  bool input = false;
  void property(const GUID &key, UINT value, VARTYPE type = VT_UI4) {
    if (!controls)
      return;
    VARIANT v = {};
    v.vt = type;
    if (type == VT_BOOL)
      v.boolVal = value ? VARIANT_TRUE : VARIANT_FALSE;
    else
      v.ulVal = value;
    controls->SetValue(&key, &v);
  }
  HRESULT media(REFGUID subtype, IMFMediaType **out) {
    ComPtr<IMFMediaType> type;
    CHECK(MFCreateMediaType(&type));
    CHECK(type->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
    CHECK(type->SetGUID(MF_MT_SUBTYPE, subtype));
    CHECK(type->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive));
    CHECK(MFSetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, w, h));
    CHECK(MFSetAttributeRatio(type.Get(), MF_MT_FRAME_RATE, fps, 1));
    CHECK(MFSetAttributeRatio(type.Get(), MF_MT_PIXEL_ASPECT_RATIO, 1, 1));
    type->SetUINT32(MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709);
    *out = type.Detach();
    return S_OK;
  }
  HRESULT start(IDXGIAdapter *adapter, IMFActivate *activation, bool hevc) {
    CHECK(D3D11CreateDevice(
        adapter, D3D_DRIVER_TYPE_UNKNOWN, nullptr,
        D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
        nullptr, 0, D3D11_SDK_VERSION, &device, nullptr, &gpu));
    ComPtr<ID3D10Multithread> mt;
    CHECK(device.As(&mt));
    mt->SetMultithreadProtected(TRUE);
    UINT token = 0;
    CHECK(MFCreateDXGIDeviceManager(&token, &manager));
    CHECK(manager->ResetDevice(device.Get(), token));
    provider = activation;
    CHECK(activation->ActivateObject(IID_PPV_ARGS(&transform)));
    ComPtr<IMFAttributes> attrs;
    CHECK(transform->GetAttributes(&attrs));
    CHECK(attrs->SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK, TRUE));
    attrs->SetUINT32(MF_LOW_LATENCY, TRUE);
    CHECK(transform.As(&events));
    pending = Microsoft::WRL::Make<TransformEvent>();
    if (!pending)
      return E_OUTOFMEMORY;
    transform.As(&controls);
    CHECK(
        transform->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER,
                                  reinterpret_cast<ULONG_PTR>(manager.Get())));
    property(CODECAPI_AVLowLatencyMode, TRUE, VT_BOOL);
    property(CODECAPI_AVEncMPVDefaultBPictureCount, 0);
    property(CODECAPI_AVEncCommonRateControlMode,
             eAVEncCommonRateControlMode_CBR);
    ComPtr<IMFMediaType> output, in;
    CHECK(media(hevc ? MFVideoFormat_HEVC : MFVideoFormat_H264, &output));
    CHECK(output->SetUINT32(MF_MT_AVG_BITRATE, rate));
    CHECK(output->SetUINT32(MF_MT_MPEG2_PROFILE, hevc ? 1 : 66));
    CHECK(transform->SetOutputType(0, output.Get(), 0));
    outputType = output;
    CHECK(media(MFVideoFormat_NV12, &in));
    CHECK(transform->SetInputType(0, in.Get(), 0));
    // Some MFTs reset their average bitrate when the media types are applied.
    property(CODECAPI_AVEncCommonMeanBitRate, rate);
    // The allocator only recycles a sample after the asynchronous MFT drops
    // its final reference. A driver without a compatible pool uses fresh NV12.
    pool.Reset();
    if (SUCCEEDED(MFCreateVideoSampleAllocatorEx(IID_PPV_ARGS(&pool))) &&
        (FAILED(pool->SetDirectXManager(manager.Get())) ||
         FAILED(pool->InitializeSampleAllocatorEx(1, 4, nullptr, in.Get()))))
      pool.Reset();
    CHECK(transform->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0));
    return transform->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
  }
  HRESULT init(UINT vendor, bool hevc) {
    ComPtr<IDXGIFactory1> factory;
    CHECK(CreateDXGIFactory1(IID_PPV_ARGS(&factory)));
    for (UINT i = 0;; i++) {
      ComPtr<IDXGIAdapter1> adapter;
      if (FAILED(factory->EnumAdapters1(i, &adapter)))
        break;
      DXGI_ADAPTER_DESC1 info = {};
      CHECK(adapter->GetDesc1(&info));
      if (info.VendorId != vendor || (info.Flags & DXGI_ADAPTER_FLAG_SOFTWARE))
        continue;
      MFT_REGISTER_TYPE_INFO src = {MFMediaType_Video, MFVideoFormat_NV12};
      MFT_REGISTER_TYPE_INFO dst = {
          MFMediaType_Video, hevc ? MFVideoFormat_HEVC : MFVideoFormat_H264};
      ComPtr<IMFAttributes> attrs;
      CHECK(MFCreateAttributes(&attrs, 1));
      CHECK(attrs->SetBlob(MFT_ENUM_ADAPTER_LUID,
                           reinterpret_cast<BYTE *>(&info.AdapterLuid),
                           sizeof(LUID)));
      IMFActivate **list = nullptr;
      UINT count = 0;
      auto enumerate = reinterpret_cast<decltype(&MFTEnum2)>(
          GetProcAddress(GetModuleHandleW(L"mfplat.dll"), "MFTEnum2"));
      if (!enumerate)
        return E_NOTIMPL;
      CHECK(enumerate(MFT_CATEGORY_VIDEO_ENCODER,
                      MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER,
                      &src, &dst, attrs.Get(), &list, &count));
      HRESULT hr = count ? start(adapter.Get(), list[0], hevc)
                         : MF_E_TOPO_CODEC_NOT_FOUND;
      for (UINT j = 0; j < count; j++)
        list[j]->Release();
      CoTaskMemFree(list);
      return hr;
    }
    return DXGI_ERROR_NOT_FOUND;
  }
  HRESULT wait(bool wantInput) {
    ULONGLONG until = GetTickCount64() + 1000;
    for (;;) {
      if (wantInput && input) {
        input = false;
        return S_OK;
      }
      const ULONGLONG now = GetTickCount64();
      if (now >= until)
        return HRESULT_FROM_WIN32(WAIT_TIMEOUT);
      ComPtr<IMFMediaEvent> event;
      CHECK(
          pending->next(events.Get(), static_cast<DWORD>(until - now), event));
      HRESULT hr;
      CHECK(event->GetStatus(&hr));
      CHECK(hr);
      MediaEventType kind;
      CHECK(event->GetType(&kind));
      if (kind == METransformNeedInput)
        input = true;
      if (kind == METransformHaveOutput && !wantInput)
        return S_OK;
    }
  }
  HRESULT reuse(const BYTE *pixels, IMFSample **sample) {
    CHECK(pool->AllocateSample(sample));
    ComPtr<IMFMediaBuffer> buffer;
    CHECK((*sample)->GetBufferByIndex(0, &buffer));
    ComPtr<IMFDXGIBuffer> dxgi;
    CHECK(buffer.As(&dxgi));
    ComPtr<ID3D11Texture2D> surface;
    CHECK(dxgi->GetResource(IID_PPV_ARGS(&surface)));
    D3D11_TEXTURE2D_DESC desc = {};
    surface->GetDesc(&desc);
    if (desc.Format != DXGI_FORMAT_NV12 || desc.Width != w ||
        desc.Height != h || desc.Usage != D3D11_USAGE_DEFAULT)
      return E_FAIL;
    UINT subresource;
    CHECK(dxgi->GetSubresourceIndex(&subresource));
    gpu->UpdateSubresource(surface.Get(), subresource, nullptr, pixels, w, 0);
    return buffer->SetCurrentLength(w * h * 3 / 2);
  }
  HRESULT encode(const BYTE *pixels, UINT bps, BYTE *out, UINT capacity,
                 UINT *written) {
    CHECK(wait(true));
    if (rate != bps) {
      property(CODECAPI_AVEncCommonMeanBitRate, bps);
      rate = bps;
    }
    ComPtr<IMFSample> sample;
    if (pool && FAILED(reuse(pixels, &sample))) {
      pool.Reset();
      sample.Reset();
    }
    if (!sample) {
      D3D11_TEXTURE2D_DESC desc = {};
      desc.Width = w;
      desc.Height = h;
      desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
      desc.Format = DXGI_FORMAT_NV12;
      D3D11_SUBRESOURCE_DATA data = {pixels, w, w * h * 3 / 2};
      ComPtr<ID3D11Texture2D> surface;
      CHECK(device->CreateTexture2D(&desc, &data, &surface));
      ComPtr<IMFMediaBuffer> buffer;
      CHECK(MFCreateDXGISurfaceBuffer(__uuidof(ID3D11Texture2D), surface.Get(),
                                      0, FALSE, &buffer));
      CHECK(buffer->SetCurrentLength(w * h * 3 / 2));
      CHECK(MFCreateSample(&sample));
      CHECK(sample->AddBuffer(buffer.Get()));
    }
    CHECK(sample->SetSampleTime(pts));
    CHECK(sample->SetSampleDuration(10000000 / fps));
    pts += 10000000 / fps;
    CHECK(transform->ProcessInput(0, sample.Get(), 0));
    // A stream change consumes an async output credit. Do not resubmit the
    // input or call ProcessOutput again until METransformHaveOutput arrives.
    for (unsigned changes = 0; ; ++changes) {
      CHECK(wait(false));
      HRESULT hr = drain(out, capacity, written);
      if (hr != MF_E_TRANSFORM_STREAM_CHANGE || changes == 3)
        return hr;
      CHECK(renegotiate());
    }
  }
  HRESULT renegotiate() {
    GUID codec;
    CHECK(outputType->GetGUID(MF_MT_SUBTYPE, &codec));
    // Keep driver-specific sequence headers, but never silently switch
    // codec or change the resolution negotiated with the viewer.
    for (DWORD i = 0; i < 32; ++i) {
      ComPtr<IMFMediaType> offered;
      if (FAILED(transform->GetOutputAvailableType(0, i, &offered)))
        break;
      GUID kind;
      UINT32 width, height;
      if (FAILED(offered->GetGUID(MF_MT_SUBTYPE, &kind)) || kind != codec ||
          FAILED(MFGetAttributeSize(offered.Get(), MF_MT_FRAME_SIZE, &width, &height)) ||
          width != w || height != h)
        continue;
      if (SUCCEEDED(transform->SetOutputType(0, offered.Get(), 0))) {
        outputType = offered;
        property(CODECAPI_AVEncCommonMeanBitRate, rate);
        return S_OK;
      }
    }
    CHECK(transform->SetOutputType(0, outputType.Get(), 0));
    property(CODECAPI_AVEncCommonMeanBitRate, rate);
    return S_OK;
  }
  HRESULT drain(BYTE *out, UINT capacity, UINT *written) {
    MFT_OUTPUT_STREAM_INFO info = {};
    CHECK(transform->GetOutputStreamInfo(0, &info));
    ComPtr<IMFSample> supplied;
    if (!(info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES)) {
      if (info.cbSize > capacity)
        return E_INVALIDARG;
      ComPtr<IMFMediaBuffer> bytes;
      CHECK(MFCreateMemoryBuffer(capacity, &bytes));
      CHECK(MFCreateSample(&supplied));
      CHECK(supplied->AddBuffer(bytes.Get()));
    }
    MFT_OUTPUT_DATA_BUFFER result = {};
    result.pSample = supplied.Get();
    DWORD status = 0;
    HRESULT hr = transform->ProcessOutput(0, 1, &result, &status);
    if (result.pEvents)
      result.pEvents->Release();
    ComPtr<IMFSample> owned;
    if (result.pSample != supplied.Get())
      owned.Attach(result.pSample);
    CHECK(hr);
    if (!result.pSample)
      return E_UNEXPECTED;
    ComPtr<IMFMediaBuffer> bytes;
    CHECK(result.pSample->ConvertToContiguousBuffer(&bytes));
    BYTE *src = nullptr;
    DWORD length = 0;
    CHECK(bytes->Lock(&src, nullptr, &length));
    if (length <= capacity) {
      memcpy(out, src, length);
      *written = length;
    }
    bytes->Unlock();
    return length <= capacity ? S_OK : MF_E_BUFFERTOOSMALL;
  }
  ~Encoder() {
    if (transform) {
      transform->ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
      if (provider)
        provider->ShutdownObject();
    }
  }
};
extern "C" void lrd_mf_release(Encoder *e) {
  delete e;
  MFShutdown();
  CoUninitialize();
}
extern "C" Encoder *lrd_mf_create(UINT vendor, UINT w, UINT h, UINT fps,
                                  UINT rate, bool hevc, HRESULT *hr) {
  static HMODULE mf =
      LoadLibraryExW(L"mfplat.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
  if (!mf) {
    *hr = E_NOTIMPL;
    return nullptr;
  }
  *hr = CoInitializeEx(nullptr, COINIT_MULTITHREADED);
  if (FAILED(*hr))
    return nullptr;
  *hr = MFStartup(MF_VERSION, MFSTARTUP_FULL);
  if (FAILED(*hr)) {
    CoUninitialize();
    return nullptr;
  }
  auto e = new (std::nothrow) Encoder;
  if (!e) {
    *hr = E_OUTOFMEMORY;
    lrd_mf_release(nullptr);
    return nullptr;
  }
  e->w = w;
  e->h = h;
  e->fps = fps;
  e->rate = rate;
  *hr = e->init(vendor, hevc);
  if (FAILED(*hr)) {
    lrd_mf_release(e);
    return nullptr;
  }
  return e;
}
extern "C" HRESULT lrd_mf_encode(Encoder *e, const BYTE *pixels, UINT rate,
                                 BYTE *out, UINT capacity, UINT *written) {
  return e->encode(pixels, rate, out, capacity, written);
}
