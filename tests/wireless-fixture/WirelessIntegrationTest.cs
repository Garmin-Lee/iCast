// Offline isolated Windows wireless media integration test for iCast.
// Drives the real iPhoneMirror.Core.dll wireless receiver and session APIs against
// MockWirelessHost.exe without opening network listeners, touching USB, or launching UI.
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
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    internal struct CoreDeviceInfo
    {
        public uint Size, Version, DeviceId, MuxPort;
        public int State, UsbConnected, PairRecordPresent, LockdownAccessible;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Udid;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)] public string Name;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string ProductType;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string OsVersion;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string ConnectionType;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 192)] public string Status;
    }

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    internal struct CoreCaptureStatus
    {
        public uint Size, Version;
        public int State;
        public uint Width, Height;
        public double Fps, DecodeMs;
        public ulong VideoFrames, AudioPackets;
        public uint AudioRate, AudioChannels;
        public int FailureKind, FailureStage, ErrorCode;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 192)] public string Message;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct CoreCaptureOptions
    {
        public uint Size, Version, Width, Height, Fps;
        public int PlayAudio;
        public float Volume;
        [MarshalAs(UnmanagedType.ByValArray, SizeConst = 5)] public uint[] Reserved;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct CoreVideoOutputStatus
    {
        public uint Size, Version, MonitorHdr;
        public int SourceHdrKnown, SourceHdr, HdrSurface, HdrEffective;
        public uint RequestedColor, RequestedDecoder, AppliedDecoder, SwitchState, DecoderMode;
        public ulong RequestedGeneration, AppliedGeneration;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct CoreVideoFrameInfo
    {
        public uint Size, Version, Width, Height, Stride, PixelFormat;
        public long Timestamp;
    }

    [StructLayout(LayoutKind.Sequential)]
    internal struct CoreAudioPacketInfo
    {
        public uint Size, Version;
        public ulong Sequence;
        public uint SampleRate;
        public ushort Channels, BitsPerSample;
    }

    internal static class CoreNative
    {
        internal const uint ApiVersion = 18;
        internal const int ResultOk = 0;
        internal const int ResultInvalidArgument = -1;
        internal const int ResultBufferTooSmall = -3;
        internal const int ResultTransportUnavailable = -4;
        internal const int ResultCaptureBackendUnavailable = -7;

        internal const int ConnectionReady = 4;
        internal const int CaptureWaitingForDevice = 2;
        internal const int CaptureHandshaking = 3;
        internal const int CaptureStreaming = 4;
        internal const int CaptureStopped = 6;
        internal const uint DecoderRuntimeExternal = 3;

        private const string Dll = "iPhoneMirror.Core.dll";

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        internal static extern IntPtr LoadLibraryExW(string fileName, IntPtr file, uint flags);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        internal static extern uint GetModuleFileNameW(IntPtr module, StringBuilder fileName, uint size);

        [DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
        internal static extern IntPtr CreateEventW(IntPtr security, bool manualReset, bool initialState, string name);

        [DllImport("kernel32.dll", SetLastError = true)]
        internal static extern bool SetEvent(IntPtr handle);

        [DllImport("kernel32.dll", SetLastError = true)]
        internal static extern uint WaitForSingleObject(IntPtr handle, uint timeoutMs);

        [DllImport("kernel32.dll", SetLastError = true)]
        internal static extern bool CloseHandle(IntPtr handle);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern uint im_api_version();

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_initialize();

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void im_shutdown();

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        private static extern IntPtr im_last_error();

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Unicode)]
        internal static extern int im_wireless_receiver_start_ex(string receiverName, string hostPath, uint width, uint height, uint frameRate);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void im_wireless_receiver_stop();

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_wireless_receiver_get_status(out int running, out int ready);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_refresh_wireless_devices([In, Out] CoreDeviceInfo[] devices, ref uint count);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl, CharSet = CharSet.Unicode)]
        internal static extern int im_wireless_session_create(string deviceId, ref CoreCaptureOptions options, out ulong handle);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_session_stop(ulong handle);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern void im_session_destroy(ulong handle);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_session_get_status(ulong handle, ref CoreCaptureStatus status);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_session_get_video_output_status(ulong handle, IntPtr hwnd, ref CoreVideoOutputStatus status);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_session_get_latest_video_timestamp(ulong handle, out long timestamp100ns);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_session_copy_latest_video_frame(ulong handle, ref CoreVideoFrameInfo info, [Out] byte[] buffer, ref uint bufferSize, uint maxWidth, uint maxHeight);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_session_copy_latest_video_frame_nv12(ulong handle, ref CoreVideoFrameInfo info, [Out] byte[] buffer, ref uint bufferSize, uint outputWidth, uint outputHeight);

        [DllImport(Dll, CallingConvention = CallingConvention.Cdecl)]
        internal static extern int im_session_copy_next_audio_packet(ulong handle, ulong afterSequence, ref CoreAudioPacketInfo info, [Out] byte[] buffer, ref uint bufferSize);

        internal static string LastError(int code)
        {
            IntPtr ptr = im_last_error();
            string message = ptr == IntPtr.Zero ? string.Empty : Marshal.PtrToStringUni(ptr);
            return string.Format(CultureInfo.InvariantCulture, "code={0} message={1}", code, message);
        }
    }

    internal static class WirelessIntegrationTest
    {
        private const uint LoadWithAlteredSearchPath = 0x00000008u;
        private const int PollTimeoutMs = 6000;
        private const int PollIntervalMs = 20;

        private static int passed;

        private static int Main(string[] args)
        {
            string kernelDir = GetArg(args, "--kernel-dir");
            string hostExe = GetArg(args, "--host-exe");
            string tempDir = GetArg(args, "--temp-dir");

            if (string.IsNullOrEmpty(kernelDir) || string.IsNullOrEmpty(hostExe) || string.IsNullOrEmpty(tempDir))
            {
                Console.Error.WriteLine("Usage: WirelessIntegrationTest.exe --kernel-dir <dir> --host-exe <exe> --temp-dir <dir>");
                return 2;
            }

            kernelDir = Path.GetFullPath(kernelDir);
            hostExe = Path.GetFullPath(hostExe);
            tempDir = Path.GetFullPath(tempDir);
            Directory.CreateDirectory(tempDir);

            string coreDllPath = Path.Combine(kernelDir, "iPhoneMirror.Core.dll");
            string logFilePath = Path.Combine(tempDir, "core-protocol.log");
            string hostReportPath = Path.Combine(tempDir, "host-report.txt");
            string eventPrefix = string.Format(
                CultureInfo.InvariantCulture,
                "Local\\NM-WirelessFixture-{0}-{1:N}",
                Process.GetCurrentProcess().Id,
                Guid.NewGuid());

            Environment.SetEnvironmentVariable("IPHONE_MIRROR_LOG_FILE", logFilePath);
            Environment.SetEnvironmentVariable(SyntheticFixture.EnvEventPrefix, eventPrefix);
            Environment.SetEnvironmentVariable(SyntheticFixture.EnvHostReport, hostReportPath);

            IntPtr emitMediaEvent = IntPtr.Zero;
            IntPtr emitFrame2Event = IntPtr.Zero;
            IntPtr emitDisconnectEvent = IntPtr.Zero;
            IntPtr disconnectSentEvent = IntPtr.Zero;
            ulong session = 0;
            bool initialized = false;
            bool receiverStarted = false;

            try
            {
                Check(File.Exists(coreDllPath), "iPhoneMirror.Core.dll not found: " + coreDllPath);
                Check(File.Exists(hostExe), "MockWirelessHost.exe not found: " + hostExe);

                IntPtr coreModule = CoreNative.LoadLibraryExW(coreDllPath, IntPtr.Zero, LoadWithAlteredSearchPath);
                Check(coreModule != IntPtr.Zero, "LoadLibraryExW failed for " + coreDllPath + " win32=" + Marshal.GetLastWin32Error());
                var loadedPath = new StringBuilder(1024);
                CoreNative.GetModuleFileNameW(coreModule, loadedPath, (uint)loadedPath.Capacity);
                Check(string.Equals(Path.GetFullPath(loadedPath.ToString()), coreDllPath, StringComparison.OrdinalIgnoreCase),
                    "Loaded Core DLL path mismatch: " + loadedPath);
                Pass("core_load (" + coreDllPath + ")");

                VerifyAbiLayout();
                Check(CoreNative.im_api_version() == CoreNative.ApiVersion, "Unexpected im_api_version");
                int initRc = CoreNative.im_initialize();
                Check(initRc == CoreNative.ResultOk, "im_initialize failed: " + CoreNative.LastError(initRc));
                initialized = true;
                Pass("abi_and_initialize");

                emitMediaEvent = CreateLocalEvent(eventPrefix, SyntheticFixture.EventEmitMedia);
                emitFrame2Event = CreateLocalEvent(eventPrefix, SyntheticFixture.EventEmitFrame2);
                emitDisconnectEvent = CreateLocalEvent(eventPrefix, SyntheticFixture.EventEmitDisconnect);
                disconnectSentEvent = CreateLocalEvent(eventPrefix, SyntheticFixture.EventDisconnectSent);

                // Verify unsupported display profile rejection before starting receiver.
                int badProfileRc = CoreNative.im_wireless_receiver_start_ex(SyntheticFixture.ReceiverName, hostExe, 640, 480, 15);
                Check(badProfileRc == CoreNative.ResultInvalidArgument,
                    "Expected InvalidArgument for unsupported capability profile, got " + badProfileRc);

                int startRc = CoreNative.im_wireless_receiver_start_ex(
                    SyntheticFixture.ReceiverName,
                    hostExe,
                    SyntheticFixture.CapabilityWidth,
                    SyntheticFixture.CapabilityHeight,
                    SyntheticFixture.CapabilityFps);
                Check(startRc == CoreNative.ResultOk, "im_wireless_receiver_start_ex failed: " + CoreNative.LastError(startRc));
                receiverStarted = true;

                WaitUntil("wireless receiver ready", () =>
                {
                    int running, ready;
                    return CoreNative.im_wireless_receiver_get_status(out running, out ready) == CoreNative.ResultOk &&
                           running == 1 && ready == 1;
                });
                Pass("receiver_start_and_ready");

                // Verify discovery count, BufferTooSmall contract, and metadata fields.
                WaitUntil("wireless device discovered", () =>
                {
                    uint count = 0;
                    return CoreNative.im_refresh_wireless_devices(null, ref count) == CoreNative.ResultOk && count == 1;
                });

                uint zeroCap = 0;
                var smallBuffer = new CoreDeviceInfo[1];
                int smallRc = CoreNative.im_refresh_wireless_devices(smallBuffer, ref zeroCap);
                Check(smallRc == CoreNative.ResultBufferTooSmall && zeroCap == 1,
                    "Expected BufferTooSmall with required count=1, got rc=" + smallRc + " count=" + zeroCap);

                var devices = new CoreDeviceInfo[1];
                devices[0].Size = (uint)Marshal.SizeOf(typeof(CoreDeviceInfo));
                devices[0].Version = CoreNative.ApiVersion;
                uint filledCount = 1;
                int listRc = CoreNative.im_refresh_wireless_devices(devices, ref filledCount);
                Check(listRc == CoreNative.ResultOk && filledCount == 1,
                    "im_refresh_wireless_devices fill failed: " + CoreNative.LastError(listRc));
                CoreDeviceInfo discovered = devices[0];
                Check(discovered.Udid == SyntheticFixture.ExpectedUdid, "Unexpected device UDID: " + discovered.Udid);
                Check(discovered.Name == SyntheticFixture.DeviceName, "Unexpected device Name: " + discovered.Name);
                Check(discovered.ProductType == SyntheticFixture.ProductType, "Unexpected ProductType: " + discovered.ProductType);
                Check(discovered.OsVersion == SyntheticFixture.OsVersion, "Unexpected OsVersion: " + discovered.OsVersion);
                Check(discovered.ConnectionType == "AirPlay", "Unexpected ConnectionType: " + discovered.ConnectionType);
                Check(discovered.UsbConnected == 0 && discovered.State == CoreNative.ConnectionReady,
                    "Unexpected connection flags: usb=" + discovered.UsbConnected + " state=" + discovered.State);
                Pass("wireless_device_discovery");

                // Create wireless capture session with PlayAudio=0 (offline, no speaker output).
                var options = new CoreCaptureOptions
                {
                    Size = (uint)Marshal.SizeOf(typeof(CoreCaptureOptions)),
                    Version = CoreNative.ApiVersion,
                    Width = 0,
                    Height = 0,
                    Fps = 0,
                    PlayAudio = 0,
                    Volume = 0.0f,
                    Reserved = new uint[5]
                };
                int createRc = CoreNative.im_wireless_session_create(discovered.Udid, ref options, out session);
                Check(createRc == CoreNative.ResultOk && session != 0,
                    "im_wireless_session_create failed: " + CoreNative.LastError(createRc));

                CoreCaptureStatus initialStatus = GetStatus(session);
                Check(initialStatus.State == CoreNative.CaptureHandshaking,
                    "Expected Handshaking right after session create, got state=" + initialStatus.State);

                var videoOut = new CoreVideoOutputStatus
                {
                    Size = (uint)Marshal.SizeOf(typeof(CoreVideoOutputStatus)),
                    Version = CoreNative.ApiVersion
                };
                int outRc = CoreNative.im_session_get_video_output_status(session, IntPtr.Zero, ref videoOut);
                Check(outRc == CoreNative.ResultOk && videoOut.DecoderMode == CoreNative.DecoderRuntimeExternal,
                    "Expected external wireless decoder mode=3, got rc=" + outRc + " mode=" + videoOut.DecoderMode);
                Pass("wireless_session_create");

                // Trigger Phase 1 media (Video Frame 1 + 2 valid PCM16 packets + 1 invalid 24-bit packet).
                Check(CoreNative.SetEvent(emitMediaEvent), "SetEvent(EmitMedia) failed");

                CoreCaptureStatus streamingStatus = default(CoreCaptureStatus);
                WaitUntil("video frame 1 and PCM packets", () =>
                {
                    streamingStatus = GetStatus(session);
                    return streamingStatus.State == CoreNative.CaptureStreaming &&
                           streamingStatus.VideoFrames >= 1 &&
                           streamingStatus.Width == 16 &&
                           streamingStatus.Height == 8 &&
                           streamingStatus.AudioPackets >= 2 &&
                           streamingStatus.AudioRate == SyntheticFixture.AudioSampleRate &&
                           streamingStatus.AudioChannels == SyntheticFixture.AudioChannels;
                });

                long ts1;
                int tsRc1 = CoreNative.im_session_get_latest_video_timestamp(session, out ts1);
                Check(tsRc1 == CoreNative.ResultOk && ts1 > 0, "Expected positive video timestamp, got rc=" + tsRc1 + " ts=" + ts1);

                // Verify BGRA8 video frame (full-range gray 243 + bottom blue-cyan chroma).
                CoreVideoFrameInfo bgraInfo;
                byte[] bgra1 = CopyLatestVideoBgra(session, out bgraInfo);
                Check(bgraInfo.Width == 16 && bgraInfo.Height == 8 && bgraInfo.Stride == 64 && bgraInfo.PixelFormat == 1,
                    "Unexpected BGRA frame 1 metadata: " + bgraInfo.Width + "x" + bgraInfo.Height + " stride=" + bgraInfo.Stride);
                Check(bgra1.Length == 512, "Unexpected BGRA frame 1 byte length: " + bgra1.Length);

                int topPixel = 1 * 64 + 4 * 4;
                Check(Math.Abs(bgra1[topPixel] - 243) <= 1 &&
                      Math.Abs(bgra1[topPixel + 1] - 243) <= 1 &&
                      Math.Abs(bgra1[topPixel + 2] - 243) <= 1 &&
                      bgra1[topPixel + 3] == 255,
                    string.Format(CultureInfo.InvariantCulture, "Full-range gray 243 mismatch: BGRA=({0},{1},{2},{3})",
                        bgra1[topPixel], bgra1[topPixel + 1], bgra1[topPixel + 2], bgra1[topPixel + 3]));

                int bottomPixel = 6 * 64 + 4 * 4;
                Check(bgra1[bottomPixel] > bgra1[bottomPixel + 2] + 30 && bgra1[bottomPixel + 3] == 255,
                    string.Format(CultureInfo.InvariantCulture, "Expected blue-dominant bottom row, got BGRA=({0},{1},{2},{3})",
                        bgra1[bottomPixel], bgra1[bottomPixel + 1], bgra1[bottomPixel + 2], bgra1[bottomPixel + 3]));

                // Verify NV12 copy preserves I420->NV12 planes accurately.
                CoreVideoFrameInfo nv12Info;
                byte[] nv12 = CopyLatestVideoNv12(session, 16, 8, out nv12Info);
                Check(nv12Info.Width == 16 && nv12Info.Height == 8 && nv12Info.Stride == 16 && nv12Info.PixelFormat == 2,
                    "Unexpected NV12 frame metadata");
                Check(nv12.Length == 192, "Unexpected NV12 byte length: " + nv12.Length);
                Check(nv12[0] == 243 && nv12[4 * 16] == 128,
                    "Unexpected NV12 Y samples: top=" + nv12[0] + " bottom=" + nv12[4 * 16]);
                Check(nv12[128] == 128 && nv12[129] == 128 && nv12[128 + 2 * 16] == 200 && nv12[128 + 2 * 16 + 1] == 90,
                    "Unexpected NV12 UV samples");
                Pass("video_frame_1_bgra_and_nv12");

                // Verify PCM packet 1 & packet 2 exact bytes, sequence monotonicity, and invalid 24-bit rejection.
                byte[] expectedPcm1 = SyntheticFixture.BuildPcmPacket(0);
                byte[] expectedPcm2 = SyntheticFixture.BuildPcmPacket(1);
                CoreAudioPacketInfo audioInfo1;
                byte[] actualPcm1 = WaitForNextAudioPacket(session, 0, out audioInfo1);
                Check(audioInfo1.SampleRate == SyntheticFixture.AudioSampleRate &&
                      audioInfo1.Channels == SyntheticFixture.AudioChannels &&
                      audioInfo1.BitsPerSample == SyntheticFixture.AudioBitsPerSample &&
                      audioInfo1.Sequence == 1,
                    "Unexpected PCM packet 1 header: seq=" + audioInfo1.Sequence + " rate=" + audioInfo1.SampleRate);
                CheckBytesEqual(expectedPcm1, actualPcm1, "PCM packet 1");

                CoreAudioPacketInfo audioInfo2;
                byte[] actualPcm2 = WaitForNextAudioPacket(session, audioInfo1.Sequence, out audioInfo2);
                Check(audioInfo2.Sequence == audioInfo1.Sequence + 1,
                    "Expected contiguous PCM sequence, got " + audioInfo1.Sequence + " -> " + audioInfo2.Sequence);
                CheckBytesEqual(expectedPcm2, actualPcm2, "PCM packet 2");

                CoreCaptureStatus afterPcmStatus = GetStatus(session);
                Check(afterPcmStatus.AudioPackets == 2,
                    "Invalid 24-bit PCM packet should be rejected; expected AudioPackets=2, got " + afterPcmStatus.AudioPackets);
                var emptyAudioInfo = new CoreAudioPacketInfo
                {
                    Size = (uint)Marshal.SizeOf(typeof(CoreAudioPacketInfo)),
                    Version = CoreNative.ApiVersion
                };
                uint emptyAudioSize = 0;
                int drainedRc = CoreNative.im_session_copy_next_audio_packet(session, audioInfo2.Sequence, ref emptyAudioInfo, null, ref emptyAudioSize);
                Check(drainedRc == CoreNative.ResultCaptureBackendUnavailable,
                    "Expected drained PCM queue (-7), got " + drainedRc);
                Pass("audio_pcm_packets_and_filtering");

                // Trigger Phase 2 media: Video Frame 2 with orientation/geometry change (8x16).
                Check(CoreNative.SetEvent(emitFrame2Event), "SetEvent(EmitFrame2) failed");
                WaitUntil("video frame 2 geometry change (8x16)", () =>
                {
                    CoreCaptureStatus st = GetStatus(session);
                    return st.VideoFrames >= 2 && st.Width == 8 && st.Height == 16;
                });
                CoreVideoFrameInfo bgraInfo2;
                byte[] bgra2 = CopyLatestVideoBgra(session, out bgraInfo2);
                Check(bgraInfo2.Width == 8 && bgraInfo2.Height == 16 && bgraInfo2.Stride == 32 && bgra2.Length == 512,
                    "Unexpected BGRA frame 2 geometry");
                Check(bgraInfo2.Timestamp >= ts1, "Expected non-decreasing video timestamp on frame 2");
                int centerPixel = 8 * 32 + 4 * 4;
                Check(bgra2[centerPixel + 2] > bgra2[centerPixel] + 30 && bgra2[centerPixel + 3] == 255,
                    string.Format(CultureInfo.InvariantCulture, "Expected warm red-dominant frame 2 pixel, got BGRA=({0},{1},{2},{3})",
                        bgra2[centerPixel], bgra2[centerPixel + 1], bgra2[centerPixel + 2], bgra2[centerPixel + 3]));
                Pass("video_frame_2_geometry_change");

                // Trigger Phase 3: Disconnect + late frame drop verification.
                ulong framesBeforeDisconnect = GetStatus(session).VideoFrames;
                Check(CoreNative.SetEvent(emitDisconnectEvent), "SetEvent(EmitDisconnect) failed");
                Check(CoreNative.WaitForSingleObject(disconnectSentEvent, PollTimeoutMs) == 0u,
                    "Timed out waiting for mock host to emit Disconnected + late video");

                WaitUntil("wireless device removed after disconnect", () =>
                {
                    uint count = 0;
                    return CoreNative.im_refresh_wireless_devices(null, ref count) == CoreNative.ResultOk && count == 0;
                });
                WaitUntil("session cleared after disconnect", () =>
                {
                    CoreCaptureStatus st = GetStatus(session);
                    return st.State == CoreNative.CaptureWaitingForDevice &&
                           st.Width == 0 && st.Height == 0 &&
                           st.AudioRate == 0 && st.AudioChannels == 0;
                });
                Thread.Sleep(80);
                CoreCaptureStatus afterLateStatus = GetStatus(session);
                Check(afterLateStatus.VideoFrames == framesBeforeDisconnect,
                    "Late frame after disconnect should be dropped; frames before=" + framesBeforeDisconnect + " after=" + afterLateStatus.VideoFrames);

                var lateFrameInfo = new CoreVideoFrameInfo
                {
                    Size = (uint)Marshal.SizeOf(typeof(CoreVideoFrameInfo)),
                    Version = CoreNative.ApiVersion
                };
                uint lateFrameSize = 0;
                int lateFrameRc = CoreNative.im_session_copy_latest_video_frame(session, ref lateFrameInfo, null, ref lateFrameSize, 0, 0);
                Check(lateFrameRc == CoreNative.ResultCaptureBackendUnavailable,
                    "Expected no video frame after disconnect (-7), got " + lateFrameRc);

                ulong rejectedSession;
                int reconnectFailRc = CoreNative.im_wireless_session_create(discovered.Udid, ref options, out rejectedSession);
                Check(reconnectFailRc == CoreNative.ResultTransportUnavailable && rejectedSession == 0,
                    "Expected TransportUnavailable (-4) for disconnected device, got " + reconnectFailRc);
                Pass("wireless_disconnect_and_late_frame_drop");

                // Phase 4: Explicit session stop/destroy and receiver stop.
                int stopRc = CoreNative.im_session_stop(session);
                Check(stopRc == CoreNative.ResultOk, "im_session_stop failed: " + CoreNative.LastError(stopRc));
                CoreCaptureStatus stoppedStatus = GetStatus(session);
                Check(stoppedStatus.State == CoreNative.CaptureStopped,
                    "Expected Stopped (6) after im_session_stop, got " + stoppedStatus.State);
                ulong destroyedHandle = session;
                session = 0;
                CoreNative.im_session_destroy(destroyedHandle);

                var staleStatus = new CoreCaptureStatus
                {
                    Size = (uint)Marshal.SizeOf(typeof(CoreCaptureStatus)),
                    Version = CoreNative.ApiVersion
                };
                int staleRc = CoreNative.im_session_get_status(destroyedHandle, ref staleStatus);
                Check(staleRc == CoreNative.ResultInvalidArgument,
                    "Expected InvalidArgument (-1) for destroyed session handle, got " + staleRc);

                CoreNative.im_wireless_receiver_stop();
                receiverStarted = false;
                int runningAfterStop, readyAfterStop;
                int statusAfterStopRc = CoreNative.im_wireless_receiver_get_status(out runningAfterStop, out readyAfterStop);
                Check(statusAfterStopRc == CoreNative.ResultOk && runningAfterStop == 0 && readyAfterStop == 0,
                    "Expected receiver stopped (0/0), got running=" + runningAfterStop + " ready=" + readyAfterStop);

                ulong afterStopSession;
                int afterStopCreateRc = CoreNative.im_wireless_session_create(discovered.Udid, ref options, out afterStopSession);
                Check(afterStopCreateRc == CoreNative.ResultTransportUnavailable && afterStopSession == 0,
                    "Expected TransportUnavailable (-4) after receiver stop, got " + afterStopCreateRc);

                // Verify graceful mock host exit via --stop-event and isolated core log.
                WaitUntil("mock host report written", () => File.Exists(hostReportPath));
                Dictionary<string, string> report = ParseKeyValueFile(hostReportPath);
                Check(GetReportValue(report, "cli_width") == SyntheticFixture.CapabilityWidth.ToString(CultureInfo.InvariantCulture) &&
                      GetReportValue(report, "cli_height") == SyntheticFixture.CapabilityHeight.ToString(CultureInfo.InvariantCulture) &&
                      GetReportValue(report, "cli_fps") == SyntheticFixture.CapabilityFps.ToString(CultureInfo.InvariantCulture),
                    "Mock host CLI capability args mismatch in " + hostReportPath);
                Check(GetReportValue(report, "stop_reason") == "stop_event",
                    "Expected mock host graceful stop_reason=stop_event, got " + GetReportValue(report, "stop_reason"));
                Pass("session_and_receiver_graceful_stop");

                CoreNative.im_shutdown();
                initialized = false;
                Check(File.Exists(logFilePath) && new FileInfo(logFilePath).Length > 0,
                    "Expected isolated Core protocol log at " + logFilePath);
                Pass("isolated_shutdown_and_log");

                Console.WriteLine("ALL PASSED (" + passed.ToString(CultureInfo.InvariantCulture) + " checks)");
                return 0;
            }
            catch (Exception error)
            {
                Console.Error.WriteLine("[FAIL] " + error.Message);
                return 1;
            }
            finally
            {
                if (session != 0)
                {
                    try { CoreNative.im_session_stop(session); } catch (Exception) { }
                    try { CoreNative.im_session_destroy(session); } catch (Exception) { }
                }
                if (receiverStarted)
                {
                    try { CoreNative.im_wireless_receiver_stop(); } catch (Exception) { }
                }
                if (initialized)
                {
                    try { CoreNative.im_shutdown(); } catch (Exception) { }
                }
                CloseEvent(disconnectSentEvent);
                CloseEvent(emitDisconnectEvent);
                CloseEvent(emitFrame2Event);
                CloseEvent(emitMediaEvent);
            }
        }

        private static void VerifyAbiLayout()
        {
            Check(IpcHeader.HeaderSize == 392, "IpcHeader.HeaderSize mismatch");
            Check(Marshal.SizeOf(typeof(CoreDeviceInfo)) == 1184, "CoreDeviceInfo ABI size mismatch");
            Check(Marshal.SizeOf(typeof(CoreCaptureStatus)) == 464, "CoreCaptureStatus ABI size mismatch");
            Check(Marshal.SizeOf(typeof(CoreCaptureOptions)) == 48, "CoreCaptureOptions ABI size mismatch");
            Check(Marshal.SizeOf(typeof(CoreVideoOutputStatus)) == 64, "CoreVideoOutputStatus ABI size mismatch");
            Check(Marshal.SizeOf(typeof(CoreVideoFrameInfo)) == 32, "CoreVideoFrameInfo ABI size mismatch");
            Check(Marshal.SizeOf(typeof(CoreAudioPacketInfo)) == 24, "CoreAudioPacketInfo ABI size mismatch");
        }

        private static IntPtr CreateLocalEvent(string prefix, string suffix)
        {
            string name = SyntheticFixture.EventName(prefix, suffix);
            IntPtr handle = CoreNative.CreateEventW(IntPtr.Zero, true, false, name);
            Check(handle != IntPtr.Zero, "CreateEventW failed for " + name);
            return handle;
        }

        private static void CloseEvent(IntPtr handle)
        {
            if (handle != IntPtr.Zero) CoreNative.CloseHandle(handle);
        }

        private static CoreCaptureStatus GetStatus(ulong session)
        {
            var status = new CoreCaptureStatus
            {
                Size = (uint)Marshal.SizeOf(typeof(CoreCaptureStatus)),
                Version = CoreNative.ApiVersion
            };
            int rc = CoreNative.im_session_get_status(session, ref status);
            Check(rc == CoreNative.ResultOk, "im_session_get_status failed: " + CoreNative.LastError(rc));
            return status;
        }

        private static byte[] CopyLatestVideoBgra(ulong session, out CoreVideoFrameInfo info)
        {
            info = new CoreVideoFrameInfo
            {
                Size = (uint)Marshal.SizeOf(typeof(CoreVideoFrameInfo)),
                Version = CoreNative.ApiVersion
            };
            uint size = 0;
            int probeRc = CoreNative.im_session_copy_latest_video_frame(session, ref info, null, ref size, 0, 0);
            Check(probeRc == CoreNative.ResultBufferTooSmall && size > 0,
                "BGRA size probe failed: rc=" + probeRc + " size=" + size);
            var pixels = new byte[size];
            int copyRc = CoreNative.im_session_copy_latest_video_frame(session, ref info, pixels, ref size, 0, 0);
            Check(copyRc == CoreNative.ResultOk, "BGRA copy failed: " + CoreNative.LastError(copyRc));
            return pixels;
        }

        private static byte[] CopyLatestVideoNv12(ulong session, uint width, uint height, out CoreVideoFrameInfo info)
        {
            info = new CoreVideoFrameInfo
            {
                Size = (uint)Marshal.SizeOf(typeof(CoreVideoFrameInfo)),
                Version = CoreNative.ApiVersion
            };
            uint size = 0;
            int probeRc = CoreNative.im_session_copy_latest_video_frame_nv12(session, ref info, null, ref size, width, height);
            Check(probeRc == CoreNative.ResultBufferTooSmall && size > 0,
                "NV12 size probe failed: rc=" + probeRc + " size=" + size);
            var buffer = new byte[size];
            int copyRc = CoreNative.im_session_copy_latest_video_frame_nv12(session, ref info, buffer, ref size, width, height);
            Check(copyRc == CoreNative.ResultOk, "NV12 copy failed: " + CoreNative.LastError(copyRc));
            return buffer;
        }

        private static byte[] WaitForNextAudioPacket(ulong session, ulong afterSequence, out CoreAudioPacketInfo info)
        {
            var deadline = Stopwatch.StartNew();
            var buffer = new byte[4096];
            while (deadline.ElapsedMilliseconds < PollTimeoutMs)
            {
                info = new CoreAudioPacketInfo
                {
                    Size = (uint)Marshal.SizeOf(typeof(CoreAudioPacketInfo)),
                    Version = CoreNative.ApiVersion
                };
                uint size = (uint)buffer.Length;
                int rc = CoreNative.im_session_copy_next_audio_packet(session, afterSequence, ref info, buffer, ref size);
                if (rc == CoreNative.ResultCaptureBackendUnavailable)
                {
                    Thread.Sleep(PollIntervalMs);
                    continue;
                }
                if (rc == CoreNative.ResultBufferTooSmall)
                {
                    buffer = new byte[size];
                    continue;
                }
                Check(rc == CoreNative.ResultOk, "im_session_copy_next_audio_packet failed: " + CoreNative.LastError(rc));
                var exact = new byte[size];
                Buffer.BlockCopy(buffer, 0, exact, 0, (int)size);
                return exact;
            }
            throw new InvalidOperationException("Timed out waiting for PCM packet after sequence " + afterSequence);
        }

        private static void WaitUntil(string description, Func<bool> condition)
        {
            var watch = Stopwatch.StartNew();
            while (watch.ElapsedMilliseconds < PollTimeoutMs)
            {
                if (condition()) return;
                Thread.Sleep(PollIntervalMs);
            }
            throw new InvalidOperationException("Timed out waiting for: " + description);
        }

        private static void CheckBytesEqual(byte[] expected, byte[] actual, string label)
        {
            Check(expected.Length == actual.Length,
                label + " length mismatch: expected=" + expected.Length + " actual=" + actual.Length);
            for (int i = 0; i < expected.Length; i++)
            {
                if (expected[i] != actual[i])
                {
                    throw new InvalidOperationException(string.Format(
                        CultureInfo.InvariantCulture,
                        "{0} mismatch at byte {1}: expected={2} actual={3}",
                        label, i, expected[i], actual[i]));
                }
            }
        }

        private static Dictionary<string, string> ParseKeyValueFile(string path)
        {
            var result = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (string line in File.ReadAllLines(path, Encoding.UTF8))
            {
                int sep = line.IndexOf('=');
                if (sep <= 0) continue;
                result[line.Substring(0, sep).Trim()] = line.Substring(sep + 1).Trim();
            }
            return result;
        }

        private static string GetReportValue(Dictionary<string, string> report, string key)
        {
            string value;
            return report.TryGetValue(key, out value) ? value : string.Empty;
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

        private static void Check(bool condition, string message)
        {
            if (!condition) throw new InvalidOperationException(message);
        }

        private static void Pass(string name)
        {
            passed++;
            Console.WriteLine("[PASS] " + name);
        }
    }
}
