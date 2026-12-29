// Offline synthetic wireless host for iCast integration testing.
// Speaks only the local named-pipe IPC protocol (IpcProtocol.h v7) with
// iPhoneMirror.Core.dll's WirelessReceiverHub. Opens zero sockets, zero USB
// handles, and zero desktop windows.
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Globalization;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace iCast.Tests.WirelessFixture
{
    internal static class MockWirelessHost
    {
        private const uint GenericRead = 0x80000000u;
        private const uint GenericWrite = 0x40000000u;
        private const uint OpenExisting = 3u;
        private const uint FileAttributeNormal = 0x80u;
        private const uint Synchronize = 0x00100000u;
        private const uint EventModifyState = 0x0002u;
        private const uint WaitObject0 = 0x00000000u;
        private const uint WaitTimeout = 0x00000102u;
        private const int ErrorFileNotFound = 2;
        private const int ErrorPipeBusy = 231;
        private const uint SafetyTimeoutMs = 20000u;

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern IntPtr CreateFileW(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool WaitNamedPipeW(string name, uint timeoutMs);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool WriteFile(IntPtr handle, IntPtr buffer, uint bytesToWrite, out uint bytesWritten, IntPtr overlapped);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool FlushFileBuffers(IntPtr handle);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern IntPtr OpenEventW(uint desiredAccess, bool inheritHandle, string name);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool SetEvent(IntPtr handle);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern IntPtr OpenProcess(uint desiredAccess, bool inheritHandle, uint processId);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern uint WaitForMultipleObjects(uint count, IntPtr[] handles, bool waitAll, uint timeoutMs);

        [DllImport("kernel32.dll", SetLastError = true)]
        private static extern bool CloseHandle(IntPtr handle);

        private static readonly IntPtr InvalidHandle = new IntPtr(-1);
        private static ulong sequence;
        private static int messagesSent;

        private static int Main(string[] args)
        {
            string pipeName = GetArg(args, "--pipe");
            string stopEventName = GetArg(args, "--stop-event");
            string receiverName = GetArg(args, "--name");
            string parentPidText = GetArg(args, "--parent-pid");
            string widthArg = GetArg(args, "--width");
            string heightArg = GetArg(args, "--height");
            string fpsArg = GetArg(args, "--fps");
            string modeArg = GetArg(args, "--mode");

            if (string.IsNullOrEmpty(pipeName) || string.IsNullOrEmpty(stopEventName))
            {
                return 2;
            }

            string eventPrefix = Environment.GetEnvironmentVariable(SyntheticFixture.EnvEventPrefix);
            string reportPath = Environment.GetEnvironmentVariable(SyntheticFixture.EnvHostReport);
            string stopReason = "unknown";

            IntPtr pipe = InvalidHandle;
            IntPtr stopEvent = IntPtr.Zero;
            IntPtr parentProcess = IntPtr.Zero;
            IntPtr emitMediaEvent = IntPtr.Zero;
            IntPtr emitFrame2Event = IntPtr.Zero;
            IntPtr emitDisconnectEvent = IntPtr.Zero;
            IntPtr disconnectSentEvent = IntPtr.Zero;

            try
            {
                pipe = ConnectPipe(pipeName);
                if (pipe == InvalidHandle)
                {
                    stopReason = "pipe_connect_failed";
                    return 3;
                }

                stopEvent = OpenEventW(Synchronize, false, stopEventName);
                uint parentPid;
                if (!string.IsNullOrEmpty(parentPidText) &&
                    uint.TryParse(parentPidText, NumberStyles.Integer, CultureInfo.InvariantCulture, out parentPid) &&
                    parentPid != 0)
                {
                    parentProcess = OpenProcess(Synchronize, false, parentPid);
                }

                if (!string.IsNullOrEmpty(eventPrefix))
                {
                    emitMediaEvent = OpenEventW(Synchronize, false, SyntheticFixture.EventName(eventPrefix, SyntheticFixture.EventEmitMedia));
                    emitFrame2Event = OpenEventW(Synchronize, false, SyntheticFixture.EventName(eventPrefix, SyntheticFixture.EventEmitFrame2));
                    emitDisconnectEvent = OpenEventW(Synchronize, false, SyntheticFixture.EventName(eventPrefix, SyntheticFixture.EventEmitDisconnect));
                    disconnectSentEvent = OpenEventW(EventModifyState, false, SyntheticFixture.EventName(eventPrefix, SyntheticFixture.EventDisconnectSent));
                }

                SendLog(pipe, string.Format(
                    CultureInfo.InvariantCulture,
                    "offline_mock_host startup pid={0} width={1} height={2} fps={3} mode={4}",
                    Process.GetCurrentProcess().Id,
                    widthArg ?? string.Empty,
                    heightArg ?? string.Empty,
                    fpsArg ?? string.Empty,
                    modeArg ?? string.Empty));

                if (!SendMessage(pipe, new IpcHeader(IpcMessageType.Ready), null))
                {
                    stopReason = "write_failed_ready";
                    return 4;
                }

                var infoHeader = new IpcHeader(IpcMessageType.DeviceInfo);
                infoHeader.DeviceId = SyntheticFixture.DeviceId;
                infoHeader.ProductType = SyntheticFixture.ProductType;
                infoHeader.OsVersion = SyntheticFixture.OsVersion;
                if (!SendMessage(pipe, infoHeader, null))
                {
                    stopReason = "write_failed_device_info";
                    return 4;
                }

                var connectedHeader = new IpcHeader(IpcMessageType.Connected);
                connectedHeader.DeviceId = SyntheticFixture.DeviceId;
                connectedHeader.DeviceName = SyntheticFixture.DeviceName;
                if (!SendMessage(pipe, connectedHeader, null))
                {
                    stopReason = "write_failed_connected";
                    return 4;
                }
                FlushFileBuffers(pipe);

                if (!WaitForPhaseOrStop(emitMediaEvent, stopEvent, parentProcess, out stopReason))
                {
                    return 0;
                }

                // Phase 1 media: Video Frame 1 + Audio Packet 1 + invalid 24-bit audio + Audio Packet 2.
                // FIFO pipe ordering ensures the invalid 24-bit packet is processed before Audio Packet 2.
                if (!SendVideo(pipe, SyntheticFixture.BuildFrame1()) ||
                    !SendAudio(pipe, SyntheticFixture.AudioSampleRate, SyntheticFixture.AudioChannels, SyntheticFixture.AudioBitsPerSample, SyntheticFixture.BuildPcmPacket(0)) ||
                    !SendAudio(pipe, SyntheticFixture.AudioSampleRate, SyntheticFixture.AudioChannels, 24, new byte[12]) ||
                    !SendAudio(pipe, SyntheticFixture.AudioSampleRate, SyntheticFixture.AudioChannels, SyntheticFixture.AudioBitsPerSample, SyntheticFixture.BuildPcmPacket(1)))
                {
                    stopReason = "write_failed_media1";
                    return 5;
                }
                FlushFileBuffers(pipe);

                if (!WaitForPhaseOrStop(emitFrame2Event, stopEvent, parentProcess, out stopReason))
                {
                    return 0;
                }

                // Phase 2 media: Video Frame 2 with changed geometry (8x16).
                if (!SendVideo(pipe, SyntheticFixture.BuildFrame2()))
                {
                    stopReason = "write_failed_frame2";
                    return 6;
                }
                FlushFileBuffers(pipe);

                if (!WaitForPhaseOrStop(emitDisconnectEvent, stopEvent, parentProcess, out stopReason))
                {
                    return 0;
                }

                // Phase 3: Disconnect followed immediately by a late video frame that Core must drop.
                var disconnectedHeader = new IpcHeader(IpcMessageType.Disconnected);
                disconnectedHeader.DeviceId = SyntheticFixture.DeviceId;
                disconnectedHeader.DeviceName = SyntheticFixture.DeviceName;
                if (!SendMessage(pipe, disconnectedHeader, null) ||
                    !SendVideo(pipe, SyntheticFixture.BuildFrame1()))
                {
                    stopReason = "write_failed_disconnect";
                    return 7;
                }
                FlushFileBuffers(pipe);
                if (disconnectSentEvent != IntPtr.Zero)
                {
                    SetEvent(disconnectSentEvent);
                }

                // Wait for Core's im_wireless_receiver_stop() to signal --stop-event.
                WaitForStop(stopEvent, parentProcess, out stopReason);
                return 0;
            }
            catch (Exception error)
            {
                stopReason = "exception:" + error.GetType().Name;
                return 9;
            }
            finally
            {
                WriteReport(reportPath, receiverName, widthArg, heightArg, fpsArg, modeArg, stopReason);
                CloseIfValid(disconnectSentEvent);
                CloseIfValid(emitDisconnectEvent);
                CloseIfValid(emitFrame2Event);
                CloseIfValid(emitMediaEvent);
                CloseIfValid(parentProcess);
                CloseIfValid(stopEvent);
                if (pipe != InvalidHandle && pipe != IntPtr.Zero) CloseHandle(pipe);
            }
        }

        private static string GetArg(string[] args, string flag)
        {
            for (int i = 0; i + 1 < args.Length; i++)
            {
                if (string.Equals(args[i], flag, StringComparison.Ordinal))
                {
                    return args[i + 1];
                }
            }
            return null;
        }

        private static IntPtr ConnectPipe(string pipeName)
        {
            for (int attempt = 0; attempt < 100; attempt++)
            {
                IntPtr handle = CreateFileW(pipeName, GenericRead | GenericWrite, 0, IntPtr.Zero, OpenExisting, FileAttributeNormal, IntPtr.Zero);
                if (handle != InvalidHandle)
                {
                    return handle;
                }
                int error = Marshal.GetLastWin32Error();
                if (error != ErrorPipeBusy && error != ErrorFileNotFound)
                {
                    return InvalidHandle;
                }
                WaitNamedPipeW(pipeName, 50);
                Thread.Sleep(10);
            }
            return InvalidHandle;
        }

        private static bool SendLog(IntPtr pipe, string message)
        {
            var header = new IpcHeader(IpcMessageType.Log);
            byte[] payload = Encoding.UTF8.GetBytes(message);
            return SendMessage(pipe, header, payload);
        }

        private static bool SendVideo(IntPtr pipe, SyntheticVideoFrame frame)
        {
            var header = new IpcHeader(IpcMessageType.Video);
            header.DeviceId = SyntheticFixture.DeviceId;
            header.DeviceName = SyntheticFixture.DeviceName;
            header.Width = frame.Width;
            header.Height = frame.Height;
            header.Stride0 = frame.StrideY;
            header.Stride1 = frame.StrideU;
            header.Stride2 = frame.StrideV;
            header.PlaneSize0 = frame.PlaneY;
            header.PlaneSize1 = frame.PlaneU;
            header.PlaneSize2 = frame.PlaneV;
            return SendMessage(pipe, header, frame.Payload);
        }

        private static bool SendAudio(IntPtr pipe, uint sampleRate, ushort channels, ushort bitsPerSample, byte[] pcm)
        {
            var header = new IpcHeader(IpcMessageType.Audio);
            header.DeviceId = SyntheticFixture.DeviceId;
            header.DeviceName = SyntheticFixture.DeviceName;
            header.SampleRate = sampleRate;
            header.Channels = channels;
            header.BitsPerSample = bitsPerSample;
            return SendMessage(pipe, header, pcm);
        }

        private static bool SendMessage(IntPtr pipe, IpcHeader header, byte[] payload)
        {
            header.Sequence = ++sequence;
            header.PayloadSize = payload == null ? 0u : (uint)payload.Length;
            byte[] headerBytes = header.ToBytes();
            if (!WriteAll(pipe, headerBytes)) return false;
            if (payload != null && payload.Length > 0 && !WriteAll(pipe, payload)) return false;
            messagesSent++;
            return true;
        }

        private static bool WriteAll(IntPtr pipe, byte[] data)
        {
            var pinned = GCHandle.Alloc(data, GCHandleType.Pinned);
            try
            {
                IntPtr basePtr = pinned.AddrOfPinnedObject();
                int offset = 0;
                while (offset < data.Length)
                {
                    uint written;
                    uint chunk = (uint)(data.Length - offset);
                    if (!WriteFile(pipe, IntPtr.Add(basePtr, offset), chunk, out written, IntPtr.Zero) || written == 0)
                    {
                        return false;
                    }
                    offset += (int)written;
                }
                return true;
            }
            finally
            {
                pinned.Free();
            }
        }

        private static bool WaitForPhaseOrStop(IntPtr phaseEvent, IntPtr stopEvent, IntPtr parentProcess, out string stopReason)
        {
            if (phaseEvent == IntPtr.Zero)
            {
                stopReason = "no_phase_event";
                return true;
            }

            var handles = new List<IntPtr>();
            int stopIndex = -1;
            int parentIndex = -1;
            int phaseIndex = -1;

            if (stopEvent != IntPtr.Zero) { stopIndex = handles.Count; handles.Add(stopEvent); }
            if (parentProcess != IntPtr.Zero) { parentIndex = handles.Count; handles.Add(parentProcess); }
            phaseIndex = handles.Count; handles.Add(phaseEvent);

            uint result = WaitForMultipleObjects((uint)handles.Count, handles.ToArray(), false, SafetyTimeoutMs);
            if (result == WaitObject0 + (uint)phaseIndex)
            {
                stopReason = "continuing";
                return true;
            }
            if (stopIndex >= 0 && result == WaitObject0 + (uint)stopIndex)
            {
                stopReason = "stop_event";
                return false;
            }
            if (parentIndex >= 0 && result == WaitObject0 + (uint)parentIndex)
            {
                stopReason = "parent_exit";
                return false;
            }
            stopReason = result == WaitTimeout ? "safety_timeout" : "wait_failed";
            return false;
        }

        private static void WaitForStop(IntPtr stopEvent, IntPtr parentProcess, out string stopReason)
        {
            var handles = new List<IntPtr>();
            int stopIndex = -1;
            int parentIndex = -1;
            if (stopEvent != IntPtr.Zero) { stopIndex = handles.Count; handles.Add(stopEvent); }
            if (parentProcess != IntPtr.Zero) { parentIndex = handles.Count; handles.Add(parentProcess); }
            if (handles.Count == 0)
            {
                stopReason = "no_wait_handles";
                return;
            }
            uint result = WaitForMultipleObjects((uint)handles.Count, handles.ToArray(), false, SafetyTimeoutMs);
            if (stopIndex >= 0 && result == WaitObject0 + (uint)stopIndex)
            {
                stopReason = "stop_event";
                return;
            }
            if (parentIndex >= 0 && result == WaitObject0 + (uint)parentIndex)
            {
                stopReason = "parent_exit";
                return;
            }
            stopReason = result == WaitTimeout ? "safety_timeout" : "wait_failed";
        }

        private static void WriteReport(string reportPath, string receiverName, string widthArg, string heightArg, string fpsArg, string modeArg, string stopReason)
        {
            if (string.IsNullOrEmpty(reportPath)) return;
            try
            {
                var sb = new StringBuilder();
                sb.AppendLine("pid=" + Process.GetCurrentProcess().Id.ToString(CultureInfo.InvariantCulture));
                sb.AppendLine("receiver_name=" + (receiverName ?? string.Empty));
                sb.AppendLine("cli_width=" + (widthArg ?? string.Empty));
                sb.AppendLine("cli_height=" + (heightArg ?? string.Empty));
                sb.AppendLine("cli_fps=" + (fpsArg ?? string.Empty));
                sb.AppendLine("cli_mode=" + (modeArg ?? string.Empty));
                sb.AppendLine("messages_sent=" + messagesSent.ToString(CultureInfo.InvariantCulture));
                sb.AppendLine("stop_reason=" + stopReason);
                File.WriteAllText(reportPath, sb.ToString(), new UTF8Encoding(false));
            }
            catch (Exception)
            {
            }
        }

        private static void CloseIfValid(IntPtr handle)
        {
            if (handle != IntPtr.Zero && handle != InvalidHandle)
            {
                CloseHandle(handle);
            }
        }
    }
}
