/* The same stand-in as desktop/src-tauri/src/vblank.rs, for the test's own web view. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <stdlib.h>
#include <time.h>
int drmWaitVBlank(int fd, void *vbl) {
  static int (*real)(int, void *);
  static long period;
  if (!period) period = 1000000000L / atoi(getenv("TM_FPS_HZ"));
  if (!real) real = dlsym(RTLD_NEXT, "drmWaitVBlank");
  if (real && real(fd, vbl) == 0) return 0;
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  long long n = t.tv_sec * 1000000000LL + t.tv_nsec;
  n = (n / period + 1) * period;
  t.tv_sec = n / 1000000000LL; t.tv_nsec = n % 1000000000LL;
  while (clock_nanosleep(CLOCK_MONOTONIC, TIMER_ABSTIME, &t, 0) == EINTR) {}
  return 0;
}

/* WebKit looks for the graphics card's output by its size in millimetres. A hidden screen has none, so it gives a real one's. */
int gdk_monitor_get_width_mm(void *m) { return atoi(getenv("TM_FPS_MM_W")); }
int gdk_monitor_get_height_mm(void *m) { return atoi(getenv("TM_FPS_MM_H")); }
