// Used only on the encoder worker's private D3D11 device. Loading the system
// compiler lazily keeps both the original-size path and the CPU fallback
// independent of shader support.
#pragma once
#include <d3dcompiler.h>

namespace {
class DesktopScaler {
  Microsoft::WRL::ComPtr<ID3D11VertexShader> vertex;
  Microsoft::WRL::ComPtr<ID3D11PixelShader> pixel;
  Microsoft::WRL::ComPtr<ID3D11SamplerState> sampler;
  Microsoft::WRL::ComPtr<ID3D11RenderTargetView> output;

  HRESULT prepare(ID3D11Device *device, ID3D11Texture2D *target) {
    static HMODULE library = LoadLibraryExW(L"d3dcompiler_47.dll", nullptr,
                                           LOAD_LIBRARY_SEARCH_SYSTEM32);
    if (!library)
      return HRESULT_FROM_WIN32(ERROR_MOD_NOT_FOUND);
    auto compile = reinterpret_cast<decltype(&D3DCompile)>(
        GetProcAddress(library, "D3DCompile"));
    if (!compile)
      return E_NOINTERFACE;
    // One full-screen triangle. Average four bilinear samples over the
    // destination pixel's footprint. A 1:1 axis needs no filtering.
    static constexpr char code[] = R"(
      struct V { float4 position : SV_Position; float2 uv : TEXCOORD; };
      V vs(uint id : SV_VertexID) {
        V v;
        v.uv = float2((id << 1) & 2, id & 2);
        v.position = float4(v.uv * float2(2,-2) + float2(-1,1), 0, 1);
        return v;
      }
      Texture2D image : register(t0);
      SamplerState linearClamp : register(s0);
      float4 ps(V v) : SV_Target {
        uint w, h;
        image.GetDimensions(w, h);
        float2 span = fwidth(v.uv);
        float2 d = clamp((span - 1.0 / float2(w,h)) * .5, 0, span * .25);
        float2 p = float2(d.x,-d.y);
        return .25 * (image.SampleLevel(linearClamp, v.uv + d, 0)
                    + image.SampleLevel(linearClamp, v.uv - d, 0)
                    + image.SampleLevel(linearClamp, v.uv + p, 0)
                    + image.SampleLevel(linearClamp, v.uv - p, 0));
      }
    )";
    Microsoft::WRL::ComPtr<ID3DBlob> vs, ps;
    DX(compile(code, sizeof(code) - 1, nullptr, nullptr, nullptr, "vs",
               "vs_4_0", 0, 0, &vs, nullptr));
    DX(compile(code, sizeof(code) - 1, nullptr, nullptr, nullptr, "ps",
               "ps_4_0", 0, 0, &ps, nullptr));
    DX(device->CreateVertexShader(vs->GetBufferPointer(), vs->GetBufferSize(),
                                  nullptr, &vertex));
    DX(device->CreatePixelShader(ps->GetBufferPointer(), ps->GetBufferSize(),
                                 nullptr, &pixel));
    D3D11_SAMPLER_DESC desc = {};
    desc.Filter = D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT;
    desc.AddressU = desc.AddressV = desc.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
    desc.ComparisonFunc = D3D11_COMPARISON_NEVER;
    desc.MaxAnisotropy = 1;
    DX(device->CreateSamplerState(&desc, &sampler));
    return device->CreateRenderTargetView(target, nullptr, &output);
  }

public:
  HRESULT scale(ID3D11Device *device, ID3D11DeviceContext *gpu,
                ID3D11Texture2D *source, ID3D11Texture2D *target,
                IDXGIKeyedMutex *mutex) {
    if (!output)
      DX(prepare(device, target));
    Microsoft::WRL::ComPtr<ID3D11ShaderResourceView> input;
    DX(device->CreateShaderResourceView(source, nullptr, &input));
    D3D11_TEXTURE2D_DESC desc = {};
    target->GetDesc(&desc);
    D3D11_VIEWPORT view = {0, 0, static_cast<float>(desc.Width),
                          static_cast<float>(desc.Height), 0, 1};
    if (mutex->AcquireSync(0, 30) != S_OK)
      return DXGI_ERROR_WAIT_TIMEOUT;
    gpu->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    gpu->VSSetShader(vertex.Get(), nullptr, 0);
    gpu->PSSetShader(pixel.Get(), nullptr, 0);
    gpu->PSSetSamplers(0, 1, sampler.GetAddressOf());
    gpu->PSSetShaderResources(0, 1, input.GetAddressOf());
    gpu->RSSetViewports(1, &view);
    gpu->OMSetRenderTargets(1, output.GetAddressOf(), nullptr);
    gpu->Draw(3, 0);
    ID3D11ShaderResourceView *empty = nullptr;
    gpu->PSSetShaderResources(0, 1, &empty);
    gpu->OMSetRenderTargets(0, nullptr, nullptr);
    DX(mutex->ReleaseSync(0));
    return device->GetDeviceRemovedReason();
  }
};
} // namespace
