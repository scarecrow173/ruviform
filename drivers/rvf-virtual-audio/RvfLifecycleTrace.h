#pragma once

#include <TraceLoggingProvider.h>

TRACELOGGING_DECLARE_PROVIDER(g_RvfLifecycleProvider);

#define RVF_LIFECYCLE_TRACE(eventName, ...)                                      \
    do {                                                                        \
        if (TraceLoggingProviderEnabled(g_RvfLifecycleProvider, 0, 0)) {         \
            LARGE_INTEGER qpcFrequency;                                         \
            const auto qpc = KeQueryPerformanceCounter(&qpcFrequency);          \
            TraceLoggingWrite(g_RvfLifecycleProvider, eventName,                 \
                TraceLoggingInt64(qpc.QuadPart, "Qpc"),                          \
                TraceLoggingInt64(qpcFrequency.QuadPart, "QpcFrequency"),         \
                TraceLoggingString(eventName, "Event"),                          \
                __VA_ARGS__);                                                    \
        }                                                                       \
    } while (0)
