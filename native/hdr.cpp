#include <dxgi1_6.h>
#include <windows.h>
#include <wrl/client.h>
using Microsoft::WRL::ComPtr;
extern "C" bool lrd_hdr_display(HMONITOR monitor) {
  ComPtr<IDXGIFactory1> factory;
  if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))))
    return false;
  for (UINT a = 0;; a++) {
    ComPtr<IDXGIAdapter1> adapter;
    if (FAILED(factory->EnumAdapters1(a, &adapter)))
      break;
    for (UINT i = 0;; i++) {
      ComPtr<IDXGIOutput> output;
      if (FAILED(adapter->EnumOutputs(i, &output)))
        break;
      ComPtr<IDXGIOutput6> color;
      DXGI_OUTPUT_DESC1 desc = {};
      if (SUCCEEDED(output.As(&color)) && SUCCEEDED(color->GetDesc1(&desc)) &&
          desc.Monitor == monitor) {
        return desc.BitsPerColor >= 10 &&
               desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
      }
    }
  }
  return false;
}
