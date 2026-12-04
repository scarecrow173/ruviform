using System;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Threading;

public static class WinMmProbe
{
    private static readonly uint[] Messages = { 0x643C90, 0x4001B0, 0x5400E0, 0x403C80 };

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct InputCaps
    {
        public ushort Manufacturer, Product;
        public uint DriverVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
        public uint Support;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct OutputCaps
    {
        public ushort Manufacturer, Product;
        public uint DriverVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Name;
        public ushort Technology, Voices, Notes, ChannelMask;
        public uint Support;
    }

    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate void InputCallback(IntPtr handle, uint message, UIntPtr instance, UIntPtr data, UIntPtr timestamp);

    [DllImport("winmm.dll")] private static extern uint midiInGetNumDevs();
    [DllImport("winmm.dll")] private static extern uint midiOutGetNumDevs();
    [DllImport("winmm.dll", ExactSpelling = true)] private static extern uint midiInGetDevCapsW(UIntPtr id, out InputCaps caps, uint size);
    [DllImport("winmm.dll", ExactSpelling = true)] private static extern uint midiOutGetDevCapsW(UIntPtr id, out OutputCaps caps, uint size);
    [DllImport("winmm.dll")] private static extern uint midiInOpen(out IntPtr handle, uint id, InputCallback callback, UIntPtr instance, uint flags);
    [DllImport("winmm.dll")] private static extern uint midiInStart(IntPtr handle);
    [DllImport("winmm.dll")] private static extern uint midiInStop(IntPtr handle);
    [DllImport("winmm.dll")] private static extern uint midiInClose(IntPtr handle);
    [DllImport("winmm.dll")] private static extern uint midiOutOpen(out IntPtr handle, uint id, IntPtr callback, UIntPtr instance, uint flags);
    [DllImport("winmm.dll")] private static extern uint midiOutShortMsg(IntPtr handle, uint data);
    [DllImport("winmm.dll")] private static extern uint midiOutClose(IntPtr handle);

    public static int Main(string[] args)
    {
        try
        {
            Console.WriteLine($"os={RuntimeInformation.OSArchitecture} process={RuntimeInformation.ProcessArchitecture} pid={Environment.ProcessId}");
            if (RuntimeInformation.ProcessArchitecture.ToString() != args[0])
                throw new InvalidOperationException("Unexpected process architecture");

            var (input, output) = FindPorts(args[2]);
            switch (args[1])
            {
                case "present": return input.HasValue && output.HasValue ? 0 : 2;
                case "absent": return !input.HasValue && !output.HasValue ? 0 : 2;
                case "send": Send(output ?? throw new InvalidOperationException("Output not found")); break;
                case "receive": Receive(input ?? throw new InvalidOperationException("Input not found"), args[3]); break;
                default: throw new ArgumentException("Unknown probe command");
            }
            return 0;
        }
        catch (Exception error)
        {
            Console.Error.WriteLine(error);
            return 1;
        }
    }

    private static (uint?, uint?) FindPorts(string name)
    {
        uint? input = null, output = null;
        uint inputs = midiInGetNumDevs(), outputs = midiOutGetNumDevs();
        Console.WriteLine($"midiInGetNumDevs={inputs} midiOutGetNumDevs={outputs}");
        for (uint id = 0; id < inputs; id++)
        {
            Check(midiInGetDevCapsW((UIntPtr)id, out InputCaps caps, (uint)Marshal.SizeOf<InputCaps>()), "midiInGetDevCapsW");
            Console.WriteLine($"WinMM input id={id} name={caps.Name}");
            if (caps.Name == name)
                input = input.HasValue ? throw new InvalidOperationException("Ambiguous input") : id;
        }
        for (uint id = 0; id < outputs; id++)
        {
            Check(midiOutGetDevCapsW((UIntPtr)id, out OutputCaps caps, (uint)Marshal.SizeOf<OutputCaps>()), "midiOutGetDevCapsW");
            Console.WriteLine($"WinMM output id={id} name={caps.Name}");
            if (caps.Name == name)
                output = output.HasValue ? throw new InvalidOperationException("Ambiguous output") : id;
        }
        return (input, output);
    }

    private static void Send(uint id)
    {
        Check(midiOutOpen(out IntPtr handle, id, IntPtr.Zero, UIntPtr.Zero, 0), "midiOutOpen");
        try
        {
            foreach (uint data in Messages)
            {
                Check(midiOutShortMsg(handle, data), "midiOutShortMsg");
                Console.WriteLine($"sent=0x{data:X6}");
                Thread.Sleep(50);
            }
        }
        finally
        {
            Check(midiOutClose(handle), "midiOutClose");
        }
    }

    private static void Receive(uint id, string readyPath)
    {
        const uint MimData = 0x3C3, CallbackFunction = 0x30000;
        var observed = new ConcurrentQueue<(uint Data, uint Timestamp)>();
        InputCallback callback = (_, message, _, data, time) =>
        {
            if (message == MimData)
                observed.Enqueue(((uint)data.ToUInt64() & 0xFFFFFF, (uint)time.ToUInt64()));
        };
        Check(midiInOpen(out IntPtr handle, id, callback, UIntPtr.Zero, CallbackFunction), "midiInOpen");
        try
        {
            Check(midiInStart(handle), "midiInStart");
            File.WriteAllText(readyPath, "ready");
            var clock = Stopwatch.StartNew();
            while (observed.Count < Messages.Length && clock.Elapsed < TimeSpan.FromSeconds(8))
                Thread.Sleep(20);
            Thread.Sleep(120);
            Check(midiInStop(handle), "midiInStop");
        }
        finally
        {
            uint close = midiInClose(handle);
            GC.KeepAlive(callback);
            Check(close, "midiInClose");
        }
        var received = observed.ToArray();
        foreach (var item in received)
            Console.WriteLine($"received=0x{item.Data:X6} timestamp_ms={item.Timestamp}");
        if (!received.Select(item => item.Data).SequenceEqual(Messages))
            throw new InvalidOperationException("WinMM callback bytes/order differ from the expected sequence");
        if (received.Zip(received.Skip(1), (a, b) => a.Timestamp > b.Timestamp).Any(backward => backward))
            throw new InvalidOperationException("WinMM callback timestamp decreased");
        Console.WriteLine("round_trip=PASS");
    }

    private static void Check(uint result, string operation)
    {
        if (result != 0)
            throw new InvalidOperationException($"{operation}: MMRESULT={result}");
    }
}
