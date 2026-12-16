// An unnamed NT texture is shared only with the encoder child. WGC recycles
// its surfaces as soon as the callback returns, so copy to an owned GPU slot.
// The keyed mutex orders the two D3D11 devices. The producer also retains its
// slot until all readers have finished with the corresponding frame.
#define NOMINMAX
#define WIN32_LEAN_AND_MEAN
#include <d3d11_4.h>
#include <dxgi1_2.h>
#include <new>
#include <windows.h>
#include <wrl/client.h>

using Microsoft::WRL::ComPtr;

namespace {
struct Slot {
  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> context;
  ComPtr<ID3D11Texture2D> texture;
  ComPtr<IDXGIKeyedMutex> mutex;
  DXGI_FORMAT format = DXGI_FORMAT_UNKNOWN;
  UINT width = 0;
  UINT height = 0;
  HANDLE handle = nullptr;

  ~Slot() {
    if (handle)
      CloseHandle(handle);
  }

  bool init(ID3D11Texture2D *source, UINT w, UINT h) {
    source->GetDevice(&device);
    if (!device || device->GetCreationFlags() & D3D11_CREATE_DEVICE_SINGLETHREADED)
      return false;
    device->GetImmediateContext(&context);
    ComPtr<ID3D11Multithread> guard;
    if (!context || FAILED(context.As(&guard)))
      return false;
    // An occasional JPEG, software fallback or resize may read this frame
    // from a different thread. Serialize immediate context access in D3D.
    guard->SetMultithreadProtected(TRUE);
    if (!guard->GetMultithreadProtected())
      return false;
    D3D11_TEXTURE2D_DESC desc = {};
    width = desc.Width = w;
    height = desc.Height = h;
    D3D11_TEXTURE2D_DESC sourceDesc = {};
    source->GetDesc(&sourceDesc);
    format = desc.Format = sourceDesc.Format;
    if (format != DXGI_FORMAT_R8G8B8A8_UNORM &&
        format != DXGI_FORMAT_B8G8R8A8_UNORM)
      return false;
    desc.SampleDesc.Count = desc.MipLevels = desc.ArraySize = 1;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET;
    desc.MiscFlags = D3D11_RESOURCE_MISC_SHARED_NTHANDLE |
                     D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX;
    ComPtr<IDXGIResource1> shared;
    return SUCCEEDED(device->CreateTexture2D(&desc, nullptr, &texture)) &&
           SUCCEEDED(texture.As(&mutex)) && SUCCEEDED(texture.As(&shared)) &&
           SUCCEEDED(shared->CreateSharedHandle(nullptr, DXGI_SHARED_RESOURCE_READ,
                                                nullptr, &handle));
  }

  bool capture(ID3D11Texture2D *source) {
    D3D11_TEXTURE2D_DESC desc = {};
    source->GetDesc(&desc);
    ComPtr<ID3D11Device> owner;
    source->GetDevice(&owner);
    if (owner.Get() != device.Get() || desc.Width != width ||
        desc.Height != height || desc.Format != format ||
        desc.ArraySize != 1 || desc.MipLevels != 1 || desc.SampleDesc.Count != 1)
      return false;
    if (mutex->AcquireSync(0, 0) != S_OK)
      return false;
    context->CopyResource(texture.Get(), source);
    return mutex->ReleaseSync(0) == S_OK &&
           SUCCEEDED(device->GetDeviceRemovedReason());
  }

  bool read(BYTE *rgba, size_t len) {
    if (len != static_cast<size_t>(width) * height * 4)
      return false;
    D3D11_TEXTURE2D_DESC desc = {};
    texture->GetDesc(&desc);
    desc.Usage = D3D11_USAGE_STAGING;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    desc.BindFlags = desc.MiscFlags = 0;
    ComPtr<ID3D11Texture2D> staging;
    if (FAILED(device->CreateTexture2D(&desc, nullptr, &staging)) ||
        mutex->AcquireSync(0, 30) != S_OK)
      return false;
    context->CopyResource(staging.Get(), texture.Get());
    if (mutex->ReleaseSync(0) != S_OK)
      return false;
    D3D11_MAPPED_SUBRESOURCE data = {};
    if (FAILED(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &data)))
      return false;
    const size_t row = static_cast<size_t>(width) * 4;
    const bool valid = data.pData && data.RowPitch >= row;
    if (valid) {
      for (size_t y = 0; y < height; ++y) {
        BYTE *dst = rgba + y * row;
        memcpy(dst, static_cast<const BYTE *>(data.pData) + y * data.RowPitch, row);
        if (format == DXGI_FORMAT_B8G8R8A8_UNORM) {
          for (size_t x = 0; x < row; x += 4) {
            BYTE blue = dst[x];
            dst[x] = dst[x + 2];
            dst[x + 2] = blue;
          }
        }
      }
    }
    context->Unmap(staging.Get(), 0);
    return valid;
  }
};
} // namespace

extern "C" void *lrd_slot_create(ID3D11Texture2D *source, UINT w, UINT h) {
  auto slot = new (std::nothrow) Slot();
  if (!slot || !slot->init(source, w, h)) {
    delete slot;
    return nullptr;
  }
  return slot;
}
extern "C" void lrd_slot_free(void *slot) { delete static_cast<Slot *>(slot); }
extern "C" bool lrd_slot_copy(void *slot, ID3D11Texture2D *src) {
  return static_cast<Slot *>(slot)->capture(src);
}
extern "C" HANDLE lrd_slot_handle(void *slot) {
  return static_cast<Slot *>(slot)->handle;
}
extern "C" bool lrd_slot_read(void *slot, BYTE *bytes, size_t len) {
  return static_cast<Slot *>(slot)->read(bytes, len);
}
