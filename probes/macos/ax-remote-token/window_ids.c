#include <stdio.h>
#include <stdlib.h>
#include <dlfcn.h>
#include <string.h>
#include <time.h>
#include <ApplicationServices/ApplicationServices.h>
typedef AXUIElementRef (*Create)(CFDataRef);
typedef AXError (*GetWin)(AXUIElementRef, uint32_t*);
int main(int argc, char** argv) {
  int pid = atoi(argv[1]); int limit = argc > 2 ? atoi(argv[2]) : 1000;
  Create create = dlsym(RTLD_DEFAULT, "_AXUIElementCreateWithRemoteToken");
  GetWin getwin = dlsym(RTLD_DEFAULT, "_AXUIElementGetWindow");
  struct timespec a, b; clock_gettime(CLOCK_MONOTONIC, &a);
  int found = 0, valid = 0;
  for (uint64_t id = 0; id < (uint64_t)limit; id++) {
    unsigned char t[20] = {0};
    memcpy(t, &pid, 4); int magic = 0x636f636f; memcpy(t + 8, &magic, 4); memcpy(t + 12, &id, 8);
    CFDataRef d = CFDataCreate(NULL, t, 20);
    AXUIElementRef el = create(d); CFRelease(d);
    if (!el) continue;
    AXUIElementSetMessagingTimeout(el, 0.05);
    CFTypeRef role = NULL;
    AXError e = AXUIElementCopyAttributeValue(el, kAXRoleAttribute, &role);
    if (e == kAXErrorSuccess && role) {
      valid++;
      if (CFStringCompare(role, CFSTR("AXWindow"), 0) == kCFCompareEqualTo) {
        uint32_t w = 0; getwin(el, &w);
        printf("id %llu AXWindow number %u\n", (unsigned long long)id, w); found++;
      }
      CFRelease(role);
    }
    CFRelease(el);
  }
  clock_gettime(CLOCK_MONOTONIC, &b);
  double ms = (b.tv_sec - a.tv_sec) * 1000.0 + (b.tv_nsec - a.tv_nsec) / 1e6;
  printf("scanned %d ids in %.1f ms, %d valid elements, %d windows\n", limit, ms, valid, found);
  return 0;
}
