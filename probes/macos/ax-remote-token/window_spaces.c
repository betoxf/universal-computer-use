#include <stdio.h>
#include <dlfcn.h>
#include <CoreFoundation/CoreFoundation.h>
#include <CoreGraphics/CoreGraphics.h>
typedef int CGSConnectionID;
typedef CGSConnectionID (*MainConn)(void);
typedef CFArrayRef (*CopySpaces)(CGSConnectionID, int, CFArrayRef);
typedef uint64_t (*ActiveSpace)(CGSConnectionID);
int main(int argc, char** argv) {
  void* h = dlopen("/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight", RTLD_LAZY);
  if (!h) { printf("no skylight\n"); return 1; }
  MainConn mc = dlsym(h, "CGSMainConnectionID");
  CopySpaces cs = dlsym(h, "CGSCopySpacesForWindows");
  ActiveSpace as = dlsym(h, "CGSGetActiveSpace");
  printf("syms %p %p %p\n", mc, cs, as);
  CGSConnectionID c = mc();
  printf("active space %llu\n", as(c));
  CFArrayRef list = CGWindowListCopyWindowInfo(kCGWindowListOptionAll, kCGNullWindowID);
  CFIndex n = CFArrayGetCount(list);
  for (CFIndex i = 0; i < n; i++) {
    CFDictionaryRef d = CFArrayGetValueAtIndex(list, i);
    CFNumberRef layer = CFDictionaryGetValue(d, kCGWindowLayer);
    int l; CFNumberGetValue(layer, kCFNumberIntType, &l);
    if (l != 0) continue;
    CFNumberRef num = CFDictionaryGetValue(d, kCGWindowNumber);
    CFStringRef owner = CFDictionaryGetValue(d, kCGWindowOwnerName);
    char ob[128]; CFStringGetCString(owner, ob, 128, kCFStringEncodingUTF8);
    CFBooleanRef on = CFDictionaryGetValue(d, kCGWindowIsOnscreen);
    CFArrayRef ids = CFArrayCreate(NULL, (const void**)&num, 1, &kCFTypeArrayCallBacks);
    CFArrayRef sp = cs(c, 0x7, ids);
    int w; CFNumberGetValue(num, kCFNumberIntType, &w);
    printf("%-24s win %d onscreen %d spaces:", ob, w, on ? CFBooleanGetValue(on) : 0);
    if (sp) { for (CFIndex k = 0; k < CFArrayGetCount(sp); k++) { uint64_t v; CFNumberGetValue(CFArrayGetValueAtIndex(sp,k), kCFNumberSInt64Type, &v); printf(" %llu", v);} }
    printf("\n");
  }
  return 0;
}
