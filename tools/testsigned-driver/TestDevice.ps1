# tools/testsigned-driver/TestDevice.ps1
# Issue #961 — devcon 非依存の root-enumerated devnode 作成・driver 結合・
# 削除ラッパ。GitHub-hosted runner に devcon が absent（evidence/rf952/
# probe-env-*.txt 実測）のため、`devcon install <inf> ROOT\<HwId>` 相当を
# setupapi/newdev の P/Invoke で実装する。
#
#   -Action create:
#     SetupDiCreateDeviceInfoList → SetupDiCreateDeviceInfo(DICD_GENERATE_ID)
#     → SetupDiSetDeviceRegistryProperty(SPDRP_HARDWAREID)
#     → SetupDiCallClassInstaller(DIF_REGISTERDEVICE) で devnode を作成し、
#     -InfPath 指定時は newdev!UpdateDriverForPlugAndPlayDevices(INSTALLFLAG_
#     FORCE) で driver を結合する。出力: `instance_id=...` / `bind_ok=...` /
#     `reboot_required=...` 行（workflow が解析して stage 記録する）。
#   -Action remove:
#     SetupDiGetClassDevs(DIGCF_ALLCLASSES, Enumerator="ROOT") を走査して
#     -InstanceId に一致する devinfo を特定し、newdev!DiUninstallDevice で
#     devnode を削除する。見つからない場合は既に削除済みとして正常終了。
#   -Action disable / enable:
#     既存 devnode の PnP 状態だけを切り替える fault-injection 制御面。
#     devnode 自体は削除せず、workflow の fault-cases stage が endpoint
#     loss/recovery を同期させる。instance 不在・権限不足・PnP 操作失敗は
#     例外として fail-closed に返し、成功時のみ disabled=/enabled= 行を出す。
#   -Action eject:
#     SurpriseRemovalOK を返す device 向けの documented removal request として
#     cfgmgr32!CM_Locate_DevNode + CM_Request_Device_Eject を実行する。
#     成功は API invocation の CR_SUCCESS を意味し、devnode absence 自体は
#     caller が別途観測する。cleanup/uninstall の authoritative 経路は
#     引き続き -Action remove (DiUninstallDevice) とする。
#
# 署名・証明書 store 変更・driver install 自体はこの script の責務外
# （workflow の runner job 内でのみ実行。worker ホストでは構文確認まで）。

[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidateSet('create', 'remove', 'disable', 'enable', 'eject')][string]$Action,
    [string]$HardwareId = 'ROOT\RvfTestSigned',
    [string]$ClassName = 'System',
    [string]$ClassGuid = '4d36e97d-e325-11ce-bfc1-08002be10318',
    [string]$DeviceDescription = 'ruviform test-signed null device',
    [string]$InfPath,
    [string]$InstanceId
)

$ErrorActionPreference = 'Stop'

$src = @'
using System;
using System.ComponentModel;
using System.Runtime.InteropServices;
using System.Text;

public static class RvfTestDevice
{
    const uint DICD_GENERATE_ID = 0x00000001;
    const uint DIF_REGISTERDEVICE = 0x00000019;
    const uint DIGCF_ALLCLASSES = 0x00000004;
    const uint SPDRP_HARDWAREID = 0x00000001;
    const uint INSTALLFLAG_FORCE = 0x00000001;
    const int ERROR_NO_MORE_ITEMS = 259;
    const int LINE_LEN = 256;

    [StructLayout(LayoutKind.Sequential)]
    public struct SP_DEVINFO_DATA
    {
        public int cbSize;
        public Guid ClassGuid;
        public uint DevInst;
        public IntPtr Reserved;
    }

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr SetupDiCreateDeviceInfoList(ref Guid ClassGuid, IntPtr hwndParent);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool SetupDiCreateDeviceInfoW(
        IntPtr DeviceInfoSet, string ClassName, ref Guid ClassGuid,
        string DeviceDescription, IntPtr hwndParent, uint CreationFlags,
        ref SP_DEVINFO_DATA DeviceInfoData);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool SetupDiSetDeviceRegistryPropertyW(
        IntPtr DeviceInfoSet, ref SP_DEVINFO_DATA DeviceInfoData,
        uint Property, byte[] PropertyBuffer, uint PropertyBufferSize);

    [DllImport("setupapi.dll", SetLastError = true)]
    static extern bool SetupDiCallClassInstaller(
        uint InstallFunction, IntPtr DeviceInfoSet, ref SP_DEVINFO_DATA DeviceInfoData);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool SetupDiGetDeviceInstanceIdW(
        IntPtr DeviceInfoSet, ref SP_DEVINFO_DATA DeviceInfoData,
        StringBuilder DeviceInstanceId, uint DeviceInstanceIdSize,
        out uint RequiredSize);

    [DllImport("setupapi.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern IntPtr SetupDiGetClassDevsW(
        IntPtr ClassGuid, string Enumerator, IntPtr hwndParent, uint Flags);

    [DllImport("setupapi.dll", SetLastError = true)]
    static extern bool SetupDiEnumDeviceInfo(
        IntPtr DeviceInfoSet, uint MemberIndex, ref SP_DEVINFO_DATA DeviceInfoData);

    [DllImport("setupapi.dll", SetLastError = true)]
    static extern bool SetupDiDestroyDeviceInfoList(IntPtr DeviceInfoSet);

    [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool UpdateDriverForPlugAndPlayDevicesW(
        IntPtr hwndParent, string HardwareId, string FullInfPath,
        uint InstallFlags, out bool bRebootRequired);

    [DllImport("newdev.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    static extern bool DiUninstallDevice(
        IntPtr hwndParent, IntPtr DeviceInfoSet,
        ref SP_DEVINFO_DATA DeviceInfoData, uint Flags, out bool NeedReboot);

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    static extern uint CM_Locate_DevNodeW(
        out uint pdnDevInst, string pDeviceID, uint ulFlags);

    [DllImport("cfgmgr32.dll", CharSet = CharSet.Unicode)]
    static extern uint CM_Request_Device_EjectW(
        uint dnDevInst, out int pVetoType,
        StringBuilder pszVetoName, uint ulNameLength, uint ulFlags);

    static readonly IntPtr InvalidHandle = new IntPtr(-1);

    static void Check(bool ok, string api)
    {
        if (!ok) {
            int err = Marshal.GetLastWin32Error();
            throw new Win32Exception(err,
                api + " failed: " + err + " " + new Win32Exception(err).Message);
        }
    }

    static IntPtr CreateInfoList(Guid classGuid)
    {
        IntPtr set = SetupDiCreateDeviceInfoList(ref classGuid, IntPtr.Zero);
        if (set == InvalidHandle || set == IntPtr.Zero) {
            throw new Win32Exception(Marshal.GetLastWin32Error(),
                "SetupDiCreateDeviceInfoList failed");
        }
        return set;
    }

    static byte[] MultiSz(string s)
    {
        return Encoding.Unicode.GetBytes(s + "\0\0");
    }

    static string InstanceIdOf(IntPtr set, ref SP_DEVINFO_DATA data)
    {
        StringBuilder sb = new StringBuilder(LINE_LEN);
        uint required;
        Check(SetupDiGetDeviceInstanceIdW(set, ref data, sb, (uint)sb.Capacity, out required),
            "SetupDiGetDeviceInstanceId");
        return sb.ToString();
    }

    public static string Create(string className, Guid classGuid,
        string hardwareId, string deviceDescription)
    {
        IntPtr set = CreateInfoList(classGuid);
        try {
            SP_DEVINFO_DATA data = new SP_DEVINFO_DATA();
            data.cbSize = Marshal.SizeOf(typeof(SP_DEVINFO_DATA));
            Check(SetupDiCreateDeviceInfoW(set, className, ref classGuid,
                    deviceDescription, IntPtr.Zero, DICD_GENERATE_ID, ref data),
                "SetupDiCreateDeviceInfo");
            byte[] hwid = MultiSz(hardwareId);
            Check(SetupDiSetDeviceRegistryPropertyW(set, ref data,
                    SPDRP_HARDWAREID, hwid, (uint)hwid.Length),
                "SetupDiSetDeviceRegistryProperty");
            Check(SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, ref data),
                "SetupDiCallClassInstaller(DIF_REGISTERDEVICE)");
            return InstanceIdOf(set, ref data);
        } finally {
            SetupDiDestroyDeviceInfoList(set);
        }
    }

    public static bool Bind(string hardwareId, string infPath, out bool rebootRequired)
    {
        bool ok = UpdateDriverForPlugAndPlayDevicesW(IntPtr.Zero, hardwareId,
            infPath, INSTALLFLAG_FORCE, out rebootRequired);
        if (!ok) {
            throw new Win32Exception(Marshal.GetLastWin32Error(),
                "UpdateDriverForPlugAndPlayDevices failed");
        }
        return ok;
    }

    public static uint Eject(string instanceId, out string detail)
    {
        uint devInst;
        uint cr = CM_Locate_DevNodeW(out devInst, instanceId, 0);
        if (cr != 0) {
            throw new Exception("CM_Locate_DevNode failed: CONFIGRET=" + cr);
        }
        int vetoType = 0;
        StringBuilder vetoName = new StringBuilder(260);
        cr = CM_Request_Device_EjectW(devInst, out vetoType, vetoName, (uint)vetoName.Capacity, 0);
        detail = "configret=" + cr + " veto_type=" + vetoType +
            " veto_name=" + vetoName.ToString();
        return cr;
    }

    public static bool Remove(string instanceId)
    {
        IntPtr set = SetupDiGetClassDevsW(IntPtr.Zero, "ROOT", IntPtr.Zero, DIGCF_ALLCLASSES);
        if (set == InvalidHandle || set == IntPtr.Zero) {
            throw new Win32Exception(Marshal.GetLastWin32Error(),
                "SetupDiGetClassDevs failed");
        }
        try {
            for (uint i = 0; ; i++) {
                SP_DEVINFO_DATA data = new SP_DEVINFO_DATA();
                data.cbSize = Marshal.SizeOf(typeof(SP_DEVINFO_DATA));
                if (!SetupDiEnumDeviceInfo(set, i, ref data)) {
                    int err = Marshal.GetLastWin32Error();
                    if (err == ERROR_NO_MORE_ITEMS) {
                        return false;
                    }
                    throw new Win32Exception(err, "SetupDiEnumDeviceInfo failed");
                }
                string id;
                try {
                    id = InstanceIdOf(set, ref data);
                } catch {
                    continue;
                }
                if (!string.Equals(id, instanceId, StringComparison.OrdinalIgnoreCase)) {
                    continue;
                }
                bool needReboot;
                Check(DiUninstallDevice(IntPtr.Zero, set, ref data, 0, out needReboot),
                    "DiUninstallDevice");
                return true;
            }
        } finally {
            SetupDiDestroyDeviceInfoList(set);
        }
    }
}
'@

Add-Type -TypeDefinition $src -ErrorAction Stop

$guid = [Guid]$ClassGuid

if ($Action -eq 'create') {
    $id = [RvfTestDevice]::Create($ClassName, $guid, $HardwareId, $DeviceDescription)
    "instance_id=$id"
    if ($InfPath) {
        $resolved = (Resolve-Path $InfPath).ProviderPath
        $reboot = $false
        $ok = [RvfTestDevice]::Bind($HardwareId, $resolved, [ref]$reboot)
        "bind_ok=$ok"
        "reboot_required=$reboot"
        "bound_inf=$resolved"
    }
} elseif ($Action -eq 'remove') {
    if (-not $InstanceId) {
        throw 'remove requires -InstanceId'
    }
    $removed = [RvfTestDevice]::Remove($InstanceId)
    "removed=$removed"
} elseif ($Action -eq 'eject') {
    if (-not $InstanceId) {
        throw 'eject requires -InstanceId'
    }
    try {
        $capProperty = Get-PnpDeviceProperty -InstanceId $InstanceId -KeyName 'DEVPKEY_Device_Capabilities' -ErrorAction Stop
        $capability = [uint32]$capProperty.Data
        "device_capabilities=0x$($capability.ToString('x8'))"
        "cap_removable=$(($capability -band 0x4) -ne 0)"
        "cap_surprise_removal_ok=$(($capability -band 0x80) -ne 0)"
    } catch {
        "device_capabilities=unavailable error=$($_.Exception.Message)"
    }
    $detail = [string]::Empty
    $configret = [RvfTestDevice]::Eject($InstanceId, [ref]$detail)
    "method=CM_Request_Device_Eject"
    $invocation = if ($configret -eq 0) { 'success' } else { 'failed' }
    "eject_invocation=$invocation"
    $detail
    if ($configret -ne 0) {
        throw "CM_Request_Device_Eject failed: $detail"
    }
} else {
    if (-not $InstanceId) {
        throw "$Action requires -InstanceId"
    }
    $device = Get-PnpDevice -InstanceId $InstanceId -ErrorAction Stop
    if ($Action -eq 'disable') {
        try {
            Disable-PnpDevice -InstanceId $device.InstanceId -Confirm:$false -ErrorAction Stop
            "method=Disable-PnpDevice"
        } catch {
            $cmdletError = $_.Exception.Message
            $pnputilOut = @(& pnputil /disable-device "$InstanceId" 2>&1)
            $pnputilExit = $LASTEXITCODE
            $pnputilOut | ForEach-Object { "pnputil-disable: $_" }
            if ($pnputilExit -ne 0) {
                throw "Disable-PnpDevice failed ($cmdletError); pnputil /disable-device exit=$pnputilExit"
            }
            "method=pnputil-disable-device"
        }
        $after = Get-PnpDevice -InstanceId $InstanceId -ErrorAction Stop
        "disabled=true"
    } else {
        try {
            Enable-PnpDevice -InstanceId $device.InstanceId -Confirm:$false -ErrorAction Stop
            "method=Enable-PnpDevice"
        } catch {
            $cmdletError = $_.Exception.Message
            $pnputilOut = @(& pnputil /enable-device "$InstanceId" 2>&1)
            $pnputilExit = $LASTEXITCODE
            $pnputilOut | ForEach-Object { "pnputil-enable: $_" }
            if ($pnputilExit -ne 0) {
                throw "Enable-PnpDevice failed ($cmdletError); pnputil /enable-device exit=$pnputilExit"
            }
            "method=pnputil-enable-device"
        }
        $after = Get-PnpDevice -InstanceId $InstanceId -ErrorAction Stop
        "enabled=true"
    }
    "instance_id=$($after.InstanceId)"
    "status=$($after.Status)"
    "class=$($after.Class)"
}
