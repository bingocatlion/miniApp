// Debug / info logging for the NAPI layer.
// OHOS: hilog (domain 0xD0B0, tag "MpSdkNapi"); host builds: stderr when MP_NAPI_HOST_LOG is defined.
// Never log tokens, tickets or payloads: only ids, codes and sizes.
#ifndef MP_NAPI_LOG_H
#define MP_NAPI_LOG_H

#if defined(__OHOS__)
#include <hilog/log.h>
#define MP_NAPI_DEBUG(fmt, ...) \
  OH_LOG_Print(LOG_APP, LOG_DEBUG, 0xD0B0, "MpSdkNapi", fmt, ##__VA_ARGS__)
#define MP_NAPI_INFO(fmt, ...) \
  OH_LOG_Print(LOG_APP, LOG_INFO, 0xD0B0, "MpSdkNapi", fmt, ##__VA_ARGS__)
#define MP_NAPI_ERROR(fmt, ...) \
  OH_LOG_Print(LOG_APP, LOG_ERROR, 0xD0B0, "MpSdkNapi", fmt, ##__VA_ARGS__)
#elif defined(MP_NAPI_HOST_LOG)
#include <cstdio>
#define MP_NAPI_DEBUG(fmt, ...) std::fprintf(stderr, "[mp_napi D] " fmt "\n", ##__VA_ARGS__)
#define MP_NAPI_INFO(fmt, ...) std::fprintf(stderr, "[mp_napi I] " fmt "\n", ##__VA_ARGS__)
#define MP_NAPI_ERROR(fmt, ...) std::fprintf(stderr, "[mp_napi E] " fmt "\n", ##__VA_ARGS__)
#else
#define MP_NAPI_DEBUG(fmt, ...) ((void)0)
#define MP_NAPI_INFO(fmt, ...) ((void)0)
#define MP_NAPI_ERROR(fmt, ...) ((void)0)
#endif

#endif  // MP_NAPI_LOG_H
