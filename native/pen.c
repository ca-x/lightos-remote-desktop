// A local compositor can consume an absolute graphics tablet via libinput.
// Never change device permissions or start a privileged helper.
#include "pen.h"
#include <fcntl.h>
#include <linux/uinput.h>
#include <string.h>
#include <unistd.h>

int lrd_pen_supported(void) {
  return geteuid() != 0 && access("/dev/uinput", W_OK) == 0;
}

static int axis(int fd, unsigned short code, int min, int max, int resolution) {
  struct uinput_abs_setup setup = {
      .code = code,
      .absinfo = {.minimum = min, .maximum = max, .resolution = resolution}};
  return ioctl(fd, UI_SET_ABSBIT, code) == 0 &&
         ioctl(fd, UI_ABS_SETUP, &setup) == 0;
}

static int create_pen(void) {
  int fd = open("/dev/uinput", O_WRONLY | O_CLOEXEC | O_NONBLOCK);
  if (fd < 0)
    return -1;
  struct uinput_setup setup = {.id = {.bustype = BUS_VIRTUAL},
                               .name = "Lazycat Remote Tablet"};
  if (ioctl(fd, UI_SET_EVBIT, EV_KEY) || ioctl(fd, UI_SET_EVBIT, EV_ABS) ||
      ioctl(fd, UI_SET_KEYBIT, BTN_TOOL_PEN) ||
      ioctl(fd, UI_SET_KEYBIT, BTN_TOOL_RUBBER) ||
      ioctl(fd, UI_SET_KEYBIT, BTN_STYLUS) ||
      ioctl(fd, UI_SET_KEYBIT, BTN_TOUCH) || !axis(fd, ABS_X, 0, 65535, 256) ||
      !axis(fd, ABS_Y, 0, 65535, 256) || !axis(fd, ABS_PRESSURE, 0, 1024, 0) ||
      !axis(fd, ABS_TILT_X, -90, 90, 0) || !axis(fd, ABS_TILT_Y, -90, 90, 0) ||
      ioctl(fd, UI_DEV_SETUP, &setup) || ioctl(fd, UI_DEV_CREATE)) {
    close(fd);
    return -1;
  }
  return fd;
}

int lrd_pen_send(uintptr_t *device, const LrdPoint *last, const LrdPoint *p) {
  if (!*device) {
    if (!lrd_pen_supported())
      return 0;
    int fd = create_pen();
    if (fd < 0)
      return 0;
    *device = (uintptr_t)fd + 1;
  }
  struct input_event batch[] = {
      {{0}, EV_KEY, BTN_TOOL_PEN, p->in_range && !p->eraser},
      {{0}, EV_KEY, BTN_TOOL_RUBBER, p->in_range && p->eraser},
      {{0}, EV_ABS, ABS_X, p->x},
      {{0}, EV_ABS, ABS_Y, p->y},
      {{0}, EV_ABS, ABS_TILT_X, p->tilt_x},
      {{0}, EV_ABS, ABS_TILT_Y, p->tilt_y},
      {{0}, EV_ABS, ABS_PRESSURE, p->pressure},
      {{0}, EV_KEY, BTN_TOUCH, p->contact},
      {{0}, EV_KEY, BTN_STYLUS, p->barrel},
      {{0}, EV_SYN, SYN_REPORT, 0},
  };
  (void)last;
  return write((int)(*device - 1), batch, sizeof batch) == sizeof batch;
}

void lrd_pen_close(uintptr_t device) {
  int fd = (int)(device - 1);
  ioctl(fd, UI_DEV_DESTROY);
  close(fd);
}
