#include <uiautomation.h>
#include <windows.h>
#include <wrl/client.h>
using Microsoft::WRL::ComPtr;

static int probe(int *bounds) {
  ComPtr<IUIAutomation> automation;
  ComPtr<IUIAutomationElement> field;
  if (FAILED(CoCreateInstance(__uuidof(CUIAutomation), nullptr,
                              CLSCTX_INPROC_SERVER,
                              IID_PPV_ARGS(&automation))) ||
      FAILED(automation->GetFocusedElement(&field)) || !field)
    return 0;
  BOOL password = FALSE, enabled = FALSE;
  CONTROLTYPEID type = 0;
  if (FAILED(field->get_CurrentIsEnabled(&enabled)) || !enabled ||
      FAILED(field->get_CurrentIsPassword(&password)) ||
      FAILED(field->get_CurrentControlType(&type)))
    return 0;
  ComPtr<IUIAutomationValuePattern> pattern;
  field->GetCurrentPatternAs(UIA_ValuePatternId, IID_PPV_ARGS(&pattern));
  BOOL readOnly = TRUE;
  if (pattern &&
      (FAILED(pattern->get_CurrentIsReadOnly(&readOnly)) || readOnly))
    return 0;
  if (!password && type != UIA_EditControlTypeId &&
      !(pattern && (type == UIA_DocumentControlTypeId ||
                    type == UIA_ComboBoxControlTypeId)))
    return 0;
  RECT r = {};
  if (SUCCEEDED(field->get_CurrentBoundingRectangle(&r))) {
    bounds[0] = r.left;
    bounds[1] = r.top;
    bounds[2] = r.right - r.left;
    bounds[3] = r.bottom - r.top;
  }
  return password ? 2 : 1;
}

extern "C" int lrd_text_focus(int *bounds) {
  if (FAILED(CoInitializeEx(nullptr, COINIT_MULTITHREADED)))
    return 0;
  int result = probe(bounds);
  CoUninitialize();
  return result;
}
