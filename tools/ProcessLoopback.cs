using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Threading;

// Keep capture filtered to the benchmark player. Only timestamps leave this class.
public sealed class ProcessLoopback : IDisposable {
    const int Rate = 44100;
    const ushort VariantBlob = 65;
    const uint ProcessLoopbackActivation = 1;
    const uint IncludeProcessTree = 0;
    const uint Loopback = 0x20000;
    const uint EventCallback = 0x40000;
    const uint Silent = 2;
    const uint TimestampError = 4;

    [StructLayout(LayoutKind.Sequential)]
    struct ActivationParams {
        public uint Type, ProcessId, Mode;
    }

    [StructLayout(LayoutKind.Sequential)]
    struct ActivationBlob {
        public ushort Type, Reserved1, Reserved2, Reserved3;
        public uint Size;
        public IntPtr Data;
    }

    [StructLayout(LayoutKind.Sequential, Pack = 2)]
    struct WaveFormat {
        public ushort Tag, Channels;
        public uint SampleRate, BytesPerSecond;
        public ushort BlockAlign, Bits, Extra;
    }

    [ComImport, Guid("1CB9AD4C-DBFA-4C32-B178-C2F568A703B2"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioClient {
        void Initialize(int share, uint flags, long duration, long period, ref WaveFormat format, IntPtr session);
        void GetBufferSize(out uint frames);
        void GetStreamLatency(out long latency);
        void GetCurrentPadding(out uint frames);
        void IsFormatSupported(int share, ref WaveFormat format, out IntPtr closest);
        void GetMixFormat(out IntPtr format);
        void GetDevicePeriod(out long normal, out long minimum);
        void Start();
        void Stop();
        void Reset();
        void SetEventHandle(IntPtr handle);
        void GetService(ref Guid id, [MarshalAs(UnmanagedType.IUnknown)] out object service);
    }

    [ComImport, Guid("C8ADBD64-E71E-48A0-A4DE-185C395CD317"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IAudioCaptureClient {
        void GetBuffer(out IntPtr data, out uint frames, out uint flags, out ulong position, out ulong timestamp);
        void ReleaseBuffer(uint frames);
        void GetNextPacketSize(out uint frames);
    }

    [ComImport, Guid("72A22D78-CDE4-431D-B8CC-843A71199B6D"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IActivation {
        void GetActivateResult(out int result, [MarshalAs(UnmanagedType.IUnknown)] out object client);
    }

    [ComImport, Guid("41D949AB-9862-444A-80F6-C261334DA5EB"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface ICompletion {
        void ActivateCompleted(IActivation operation);
    }

    [ComImport, Guid("94EA2B94-E9CC-49E0-C0FF-EE64CA8F5B90"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    public interface IAgileObject {}

    [ComVisible(true), ClassInterface(ClassInterfaceType.None)]
    public sealed class Completion : ICompletion, IAgileObject {
        internal readonly ManualResetEventSlim Ready = new ManualResetEventSlim();
        internal object Client;
        internal Exception Error;

        public void ActivateCompleted(IActivation operation) {
            try {
                int result;
                operation.GetActivateResult(out result, out Client);
                Marshal.ThrowExceptionForHR(result);
            } catch (Exception error) {
                Error = error;
            } finally {
                Ready.Set();
            }
        }
    }

    [DllImport("mmdevapi.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
    static extern int ActivateAudioInterfaceAsync(string device, ref Guid id, ref ActivationBlob options,
        ICompletion completion, out IActivation operation);

    IAudioClient client;
    IAudioCaptureClient capture;
    bool started;
    readonly Thread worker;
    readonly AutoResetEvent packetReady = new AutoResetEvent(false);
    readonly ManualResetEventSlim workerReady = new ManualResetEventSlim();
    readonly Queue<AudioSpan> spans = new Queue<AudioSpan>();
    volatile bool stopping;
    Exception failure;

    struct AudioSpan {
        public double First, Last;
    }

    public ProcessLoopback(int processId) {
        worker = new Thread(() => Capture(processId)) { IsBackground = true };
        worker.SetApartmentState(ApartmentState.MTA);
        worker.Start();
        workerReady.Wait();
        if (failure != null) {
            Dispose();
            throw new InvalidOperationException("Could not start process loopback.", failure);
        }
    }

    void Initialize(int processId) {
        var completion = new Completion();
        var parameters = new ActivationParams {
            Type = ProcessLoopbackActivation, ProcessId = (uint)processId, Mode = IncludeProcessTree
        };
        var blob = new ActivationBlob { Type = VariantBlob, Size = (uint)Marshal.SizeOf(parameters) };
        blob.Data = Marshal.AllocHGlobal((int)blob.Size);
        IActivation operation = null;
        try {
            Marshal.StructureToPtr(parameters, blob.Data, false);
            var id = typeof(IAudioClient).GUID;
            Marshal.ThrowExceptionForHR(ActivateAudioInterfaceAsync("VAD\\Process_Loopback", ref id,
                ref blob, completion, out operation));
            if (!completion.Ready.Wait(3000)) throw new TimeoutException("Process loopback activation timed out.");
            if (completion.Error != null) throw completion.Error;
            client = (IAudioClient)completion.Client;
            var format = new WaveFormat {
                Tag = 1, Channels = 2, SampleRate = Rate, BytesPerSecond = Rate * 4, BlockAlign = 4, Bits = 16
            };
            client.Initialize(0, Loopback | EventCallback, 10000000, 0, ref format, IntPtr.Zero);
            id = typeof(IAudioCaptureClient).GUID;
            object service;
            client.GetService(ref id, out service);
            capture = (IAudioCaptureClient)service;
            client.SetEventHandle(packetReady.SafeWaitHandle.DangerousGetHandle());
            client.Start();
            started = true;
        } finally {
            if (operation != null) Marshal.ReleaseComObject(operation);
            Marshal.FreeHGlobal(blob.Data);
        }
    }

    public static double NowMilliseconds() {
        return Stopwatch.GetTimestamp() * (1000.0 / Stopwatch.Frequency);
    }

    public double WaitForAudio(double after, int timeoutMs) {
        double deadline = NowMilliseconds() + timeoutMs;
        lock (spans) {
            while (NowMilliseconds() < deadline) {
                if (failure != null) throw new InvalidOperationException("Process loopback stopped.", failure);
                while (spans.Count > 0) {
                    var span = spans.Dequeue();
                    if (span.Last >= after) return Math.Max(after, span.First);
                }
                Monitor.Wait(spans, (int)Math.Max(1, deadline - NowMilliseconds()));
            }
        }
        throw new TimeoutException("No timestamped audio from the player within the probe interval.");
    }

    public void VerifySilence(int durationMs) {
        try {
            WaitForAudio(NowMilliseconds(), durationMs);
        } catch (TimeoutException) {
            return;
        }
        throw new InvalidOperationException("The player emitted audio before the playback command.");
    }

    void Capture(int processId) {
        try {
            Initialize(processId);
            workerReady.Set();
            while (!stopping) {
                packetReady.WaitOne(100);
                ReadPackets();
            }
        } catch (Exception error) {
            lock (spans) {
                failure = error;
                Monitor.PulseAll(spans);
            }
        } finally {
            workerReady.Set();
            if (capture != null) Marshal.ReleaseComObject(capture);
            if (client != null) {
                try { if (started) client.Stop(); }
                finally { Marshal.ReleaseComObject(client); }
            }
        }
    }

    void ReadPackets() {
        while (!stopping) {
            uint available;
            capture.GetNextPacketSize(out available);
            if (available == 0) return;
            IntPtr data;
            uint frames, flags;
            ulong position, timestamp;
            capture.GetBuffer(out data, out frames, out flags, out position, out timestamp);
            if (frames == 0) continue;
            try {
                if ((flags & (Silent | TimestampError)) != 0) continue;
                double start = timestamp / 10000.0;
                int first = -1;
                int last = -1;
                for (int i = 0; i < frames; i++) {
                    if (Math.Abs((int)Marshal.ReadInt16(data, i * 4)) >= 16 ||
                        Math.Abs((int)Marshal.ReadInt16(data, i * 4 + 2)) >= 16) {
                        if (first < 0) first = i;
                        last = i;
                    }
                }
                if (first >= 0) {
                    lock (spans) {
                        if (spans.Count == 512) spans.Dequeue();
                        spans.Enqueue(new AudioSpan {
                            First = start + first * (1000.0 / Rate),
                            Last = start + last * (1000.0 / Rate)
                        });
                        Monitor.PulseAll(spans);
                    }
                }
            } finally {
                capture.ReleaseBuffer(frames);
            }
        }
    }

    public void Dispose() {
        if (stopping) return;
        stopping = true;
        packetReady.Set();
        worker.Join();
        packetReady.Dispose();
        workerReady.Dispose();
    }
}
