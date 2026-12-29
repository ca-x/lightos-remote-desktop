#include <stdint.h>
typedef struct {
  int32_t x, y, pressure, tilt_x, tilt_y, contact, eraser, barrel, in_range;
} LrdPoint;
#ifdef __cplusplus
extern "C" {
#endif
int lrd_pen_supported(void);
int lrd_pen_send(uintptr_t *, const LrdPoint *, const LrdPoint *);
void lrd_pen_close(uintptr_t);
#ifdef __cplusplus
}
#endif
