/*++

Copyright (c) Microsoft Corporation All Rights Reserved

Module Name:

    WmiControlProbe.h

Abstract:

    rf#1034 diagnostic-only driver-owned WMI control/callsite probe.

--*/

#ifndef _RVF_WMI_CONTROL_PROBE_H_
#define _RVF_WMI_CONTROL_PROBE_H_

#include <portcls.h>

NTSTATUS
RvfWmiProbeRegister
(
    _In_ PDEVICE_OBJECT DeviceObject,
    _In_opt_ PPORTWMIREGISTRATION PortWmiRegistration,
    _In_ NTSTATUS QueryStatus
);

VOID
RvfWmiProbeUnregister
(
    _In_ PDEVICE_OBJECT DeviceObject
);

VOID
RvfWmiProbeMirrorWriteEtwEvent
(
    _In_ EPcMiniportEngineEvent MiniportEventType,
    _In_ ULONGLONG Data1,
    _In_ ULONGLONG Data2,
    _In_ ULONGLONG Data3,
    _In_ ULONGLONG Data4,
    _In_ NTSTATUS ForwardStatus,
    _In_ BOOLEAN HelperPresent
);

#define RVF_WMI_PROBE_SCHEMA_POSITION_SAMPLE       2
#define RVF_WMI_PROBE_KIND_POSITION_SAMPLE         4
#define RVF_WMI_PROBE_POSITION_PAYLOAD_BYTES       208

#define RVF_WMI_PROBE_POSITION_SURFACE_NONE        0
#define RVF_WMI_PROBE_POSITION_SURFACE_GET_POSITION 1
#define RVF_WMI_PROBE_POSITION_SURFACE_GET_PRESENTATION_POSITION 2
#define RVF_WMI_PROBE_POSITION_SURFACE_COUNT       3

#define RVF_WMI_PROBE_POSITION_FIRST_SAMPLES       4ULL
#define RVF_WMI_PROBE_POSITION_SAMPLE_INTERVAL     32ULL
#define RVF_WMI_PROBE_POSITION_EMIT_LIMIT_PER_KEY  256ULL
#define RVF_WMI_PROBE_POSITION_BASELINE_EMIT_LIMIT_PER_KEY 192ULL
#define RVF_WMI_PROBE_POSITION_ANOMALY_EMIT_LIMIT_PER_KEY  64ULL
#define RVF_WMI_PROBE_POSITION_BURST_TRIGGER_LIMIT_PER_KEY 4ULL
#define RVF_WMI_PROBE_POSITION_BURST_WINDOW_CALLS          32ULL
#define RVF_WMI_PROBE_POSITION_BURST_WINDOW_100NS          2500000ULL
#define RVF_WMI_PROBE_POSITION_BURST_FOLLOWUP_EMIT_LIMIT   12ULL
#define RVF_WMI_PROBE_POSITION_BURST_MIN_INTERVAL_100NS    20000ULL

#define RVF_WMI_PROBE_POSITION_FLAG_PREVIOUS_VALID              0x00000001
#define RVF_WMI_PROBE_POSITION_FLAG_RAW_QPC_NEGATIVE_STEP       0x00000002
#define RVF_WMI_PROBE_POSITION_FLAG_LINEAR_NEGATIVE_STEP        0x00000004
#define RVF_WMI_PROBE_POSITION_FLAG_PRESENTATION_NEGATIVE_STEP  0x00000008
#define RVF_WMI_PROBE_POSITION_FLAG_PLAY_NEGATIVE_STEP          0x00000010
#define RVF_WMI_PROBE_POSITION_FLAG_WRITE_NEGATIVE_STEP         0x00000020
#define RVF_WMI_PROBE_POSITION_FLAG_EMIT_CAP_REACHED            0x00000040
#define RVF_WMI_PROBE_POSITION_FLAG_NEGATIVE_STEP_TRIGGER       0x00000080
#define RVF_WMI_PROBE_POSITION_FLAG_BURST_FOLLOWUP              0x00000100
#define RVF_WMI_PROBE_POSITION_FLAG_BURST_ACTIVE                0x00000200
#define RVF_WMI_PROBE_POSITION_FLAG_BURST_TRIGGER_CAP_REACHED   0x00000400
#define RVF_WMI_PROBE_POSITION_FLAG_PROBE_ENABLED               0x00010000
#define RVF_WMI_PROBE_POSITION_FLAG_PROBE_REGISTERED            0x00020000
#define RVF_WMI_PROBE_POSITION_FLAG_LOGGER_HANDLE               0x00040000

typedef struct _RVF_WMI_PROBE_POSITION_STREAM_STATE
{
    ULONGLONG   StreamToken;
    ULONGLONG   CallCount;
    ULONGLONG   EmitCount;
    ULONGLONG   PreviousCallIndex;
    ULONGLONG   PreviousRawQpc;
    ULONGLONG   PreviousLinearPosition;
    ULONGLONG   PreviousPresentationPosition;
    ULONGLONG   PreviousPlayOffset;
    ULONGLONG   PreviousWriteOffset;
    ULONGLONG   BaselineEmitCount;
    ULONGLONG   AnomalyEmitCount;
    ULONGLONG   BurstTriggerCount;
    ULONGLONG   BurstStartCallIndex;
    ULONGLONG   BurstStartInterruptTime100ns;
    ULONGLONG   BurstLastEmitInterruptTime100ns;
    ULONGLONG   BurstFollowupEmitCount;
    BOOLEAN     PreviousValid;
    BOOLEAN     BurstActive;
    BOOLEAN     Reserved[6];
} RVF_WMI_PROBE_POSITION_STREAM_STATE, *PRVF_WMI_PROBE_POSITION_STREAM_STATE;

typedef struct _RVF_WMI_PROBE_POSITION_SAMPLE
{
    ULONG       CallSurface;
    ULONG       StreamState;
    ULONG       Status;
    ULONG       Flags;
    ULONGLONG   StreamToken;
    ULONGLONG   EndpointFacts;
    ULONGLONG   RawQpc;
    ULONGLONG   QpcFrequency;
    ULONGLONG   LinearPosition;
    ULONGLONG   PresentationPosition;
    ULONGLONG   PlayOffset;
    ULONGLONG   WriteOffset;
    ULONGLONG   CallIndex;
    ULONGLONG   EmitIndex;
    ULONGLONG   PreviousCallIndex;
    ULONGLONG   PreviousRawQpc;
    ULONGLONG   PreviousLinearPosition;
    ULONGLONG   PreviousPresentationPosition;
    ULONGLONG   PreviousPlayOffset;
    ULONGLONG   PreviousWriteOffset;
} RVF_WMI_PROBE_POSITION_SAMPLE, *PRVF_WMI_PROBE_POSITION_SAMPLE;

BOOLEAN
RvfWmiProbePositionEnabled();

BOOLEAN
RvfWmiProbeCapturePositionSample
(
    _Inout_ PRVF_WMI_PROBE_POSITION_STREAM_STATE State,
    _In_ ULONG CallSurface,
    _In_ ULONG StreamState,
    _In_ NTSTATUS Status,
    _In_ ULONG DeviceType,
    _In_ ULONG Pin,
    _In_ BOOLEAN Capture,
    _In_ ULONGLONG RawQpc,
    _In_ ULONGLONG QpcFrequency,
    _In_ ULONGLONG LinearPosition,
    _In_ ULONGLONG PresentationPosition,
    _In_ ULONGLONG PlayOffset,
    _In_ ULONGLONG WriteOffset,
    _Out_ PRVF_WMI_PROBE_POSITION_SAMPLE Sample
);

VOID
RvfWmiProbeWritePositionSample
(
    _In_ PRVF_WMI_PROBE_POSITION_SAMPLE Sample
);

#endif // _RVF_WMI_CONTROL_PROBE_H_
