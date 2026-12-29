// Offline wireless IPC protocol & synthetic media fixtures for iCast.
// Mirrors work/upstream/iPhoneMirror-1.8.3/src/WirelessHost/IpcProtocol.h (v7, 392 bytes).
using System;
using System.Text;

namespace iCast.Tests.WirelessFixture
{
    internal enum IpcMessageType : ushort
    {
        Ready = 1,
        Connected = 2,
        Disconnected = 3,
        Video = 4,
        Audio = 5,
        Log = 6,
        DeviceInfo = 7,
        MediaPlay = 8,
        MediaStop = 9,
        PlaybackState = 10,
        MediaPause = 11,
        MediaResume = 12,
        MediaSeek = 13,
        MediaStopRequest = 14,
        MediaVolume = 15
    }

    internal sealed class IpcHeader
    {
        internal const uint IpcMagic = 0x50414D49u; // "IMAP"
        internal const ushort IpcVersion = 7;
        internal const int HeaderSize = 392;
        internal const int DeviceIdBytes = 64;
        internal const int DeviceNameBytes = 128;
        internal const int ProductTypeBytes = 64;
        internal const int OsVersionBytes = 32;

        internal uint Magic { get; set; }
        internal ushort Version { get; set; }
        internal IpcMessageType Type { get; set; }
        internal uint PayloadSize { get; set; }
        internal uint Width { get; set; }
        internal uint Height { get; set; }
        internal uint Stride0 { get; set; }
        internal uint Stride1 { get; set; }
        internal uint Stride2 { get; set; }
        internal uint PlaneSize0 { get; set; }
        internal uint PlaneSize1 { get; set; }
        internal uint PlaneSize2 { get; set; }
        internal uint SampleRate { get; set; }
        internal ushort Channels { get; set; }
        internal ushort BitsPerSample { get; set; }
        internal ulong Sequence { get; set; }
        internal ulong MediaCommandId { get; set; }
        internal double MediaDuration { get; set; }
        internal double MediaPosition { get; set; }
        internal double MediaRate { get; set; }
        internal double MediaVolume { get; set; }
        internal uint Reserved { get; set; }
        internal string DeviceId { get; set; }
        internal string DeviceName { get; set; }
        internal string ProductType { get; set; }
        internal string OsVersion { get; set; }

        internal IpcHeader(IpcMessageType type)
        {
            Magic = IpcMagic;
            Version = IpcVersion;
            Type = type;
        }

        internal byte[] ToBytes()
        {
            var buffer = new byte[HeaderSize];
            int offset = 0;
            WriteUInt32(buffer, ref offset, Magic);
            WriteUInt16(buffer, ref offset, Version);
            WriteUInt16(buffer, ref offset, (ushort)Type);
            WriteUInt32(buffer, ref offset, PayloadSize);
            WriteUInt32(buffer, ref offset, Width);
            WriteUInt32(buffer, ref offset, Height);
            WriteUInt32(buffer, ref offset, Stride0);
            WriteUInt32(buffer, ref offset, Stride1);
            WriteUInt32(buffer, ref offset, Stride2);
            WriteUInt32(buffer, ref offset, PlaneSize0);
            WriteUInt32(buffer, ref offset, PlaneSize1);
            WriteUInt32(buffer, ref offset, PlaneSize2);
            WriteUInt32(buffer, ref offset, SampleRate);
            WriteUInt16(buffer, ref offset, Channels);
            WriteUInt16(buffer, ref offset, BitsPerSample);
            WriteUInt64(buffer, ref offset, Sequence);
            WriteUInt64(buffer, ref offset, MediaCommandId);
            WriteDouble(buffer, ref offset, MediaDuration);
            WriteDouble(buffer, ref offset, MediaPosition);
            WriteDouble(buffer, ref offset, MediaRate);
            WriteDouble(buffer, ref offset, MediaVolume);
            WriteUInt32(buffer, ref offset, Reserved);
            WriteUtf8Fixed(buffer, ref offset, DeviceId, DeviceIdBytes);
            WriteUtf8Fixed(buffer, ref offset, DeviceName, DeviceNameBytes);
            WriteUtf8Fixed(buffer, ref offset, ProductType, ProductTypeBytes);
            WriteUtf8Fixed(buffer, ref offset, OsVersion, OsVersionBytes);
            if (offset != HeaderSize)
            {
                throw new InvalidOperationException("Unexpected IpcHeader serialized size: " + offset);
            }
            return buffer;
        }

        private static void WriteUInt16(byte[] dst, ref int offset, ushort value)
        {
            dst[offset++] = (byte)(value & 0xFF);
            dst[offset++] = (byte)((value >> 8) & 0xFF);
        }

        private static void WriteUInt32(byte[] dst, ref int offset, uint value)
        {
            dst[offset++] = (byte)(value & 0xFF);
            dst[offset++] = (byte)((value >> 8) & 0xFF);
            dst[offset++] = (byte)((value >> 16) & 0xFF);
            dst[offset++] = (byte)((value >> 24) & 0xFF);
        }

        private static void WriteUInt64(byte[] dst, ref int offset, ulong value)
        {
            for (int i = 0; i < 8; i++)
            {
                dst[offset++] = (byte)((value >> (i * 8)) & 0xFF);
            }
        }

        private static void WriteDouble(byte[] dst, ref int offset, double value)
        {
            WriteUInt64(dst, ref offset, (ulong)BitConverter.DoubleToInt64Bits(value));
        }

        private static void WriteUtf8Fixed(byte[] dst, ref int offset, string text, int fieldBytes)
        {
            if (!string.IsNullOrEmpty(text))
            {
                byte[] encoded = Encoding.UTF8.GetBytes(text);
                int count = Math.Min(encoded.Length, fieldBytes - 1);
                Buffer.BlockCopy(encoded, 0, dst, offset, count);
            }
            offset += fieldBytes;
        }
    }

    internal sealed class SyntheticVideoFrame
    {
        internal uint Width;
        internal uint Height;
        internal uint StrideY;
        internal uint StrideU;
        internal uint StrideV;
        internal uint PlaneY;
        internal uint PlaneU;
        internal uint PlaneV;
        internal byte[] Payload;
    }

    internal static class SyntheticFixture
    {
        internal const string EnvEventPrefix = "NM_WIRELESS_FIXTURE_EVENT_PREFIX";
        internal const string EnvHostReport = "NM_WIRELESS_FIXTURE_HOST_REPORT";

        internal const string EventEmitMedia = "EmitMedia";
        internal const string EventEmitFrame2 = "EmitFrame2";
        internal const string EventEmitDisconnect = "EmitDisconnect";
        internal const string EventDisconnectSent = "DisconnectSent";

        internal const string ReceiverName = "iCast Offline Fixture";
        internal const uint CapabilityWidth = 1280;
        internal const uint CapabilityHeight = 720;
        internal const uint CapabilityFps = 30;

        internal const string DeviceId = "02:AA:BB:CC:DD:01";
        internal const string ExpectedUdid = "airplay://" + DeviceId;
        internal const string DeviceName = "Offline Synthetic iPhone";
        internal const string ProductType = "iPhone18,3";
        internal const string OsVersion = "26.0";

        internal const uint AudioSampleRate = 48000;
        internal const ushort AudioChannels = 2;
        internal const ushort AudioBitsPerSample = 16;
        internal const int AudioPacketFrames = 240; // 5 ms at 48 kHz (960 bytes)

        internal static string EventName(string prefix, string suffix)
        {
            return prefix + "-" + suffix;
        }

        // 16x8 I420 frame:
        // - Top 4 rows: full-range neutral gray Y=243, U=128, V=128 (must not clip to 255).
        // - Bottom 4 rows: blue-cyan chroma Y=128, U=200, V=90 (B >> R in BGRA8).
        internal static SyntheticVideoFrame BuildFrame1()
        {
            const uint width = 16;
            const uint height = 8;
            const uint chromaWidth = width / 2;
            const uint chromaHeight = height / 2;
            const uint ySize = width * height;
            const uint uvSize = chromaWidth * chromaHeight;
            var payload = new byte[ySize + uvSize + uvSize];

            for (uint row = 0; row < height; row++)
            {
                byte y = row < height / 2 ? (byte)243 : (byte)128;
                for (uint col = 0; col < width; col++)
                {
                    payload[row * width + col] = y;
                }
            }

            uint uOffset = ySize;
            uint vOffset = ySize + uvSize;
            for (uint row = 0; row < chromaHeight; row++)
            {
                byte u = row < chromaHeight / 2 ? (byte)128 : (byte)200;
                byte v = row < chromaHeight / 2 ? (byte)128 : (byte)90;
                for (uint col = 0; col < chromaWidth; col++)
                {
                    payload[uOffset + row * chromaWidth + col] = u;
                    payload[vOffset + row * chromaWidth + col] = v;
                }
            }

            return new SyntheticVideoFrame
            {
                Width = width,
                Height = height,
                StrideY = width,
                StrideU = chromaWidth,
                StrideV = chromaWidth,
                PlaneY = ySize,
                PlaneU = uvSize,
                PlaneV = uvSize,
                Payload = payload
            };
        }

        // 8x16 I420 frame simulating orientation/geometry change:
        // - Warm red-orange tint Y=200, U=90, V=190 (R >> B in BGRA8).
        internal static SyntheticVideoFrame BuildFrame2()
        {
            const uint width = 8;
            const uint height = 16;
            const uint chromaWidth = width / 2;
            const uint chromaHeight = height / 2;
            const uint ySize = width * height;
            const uint uvSize = chromaWidth * chromaHeight;
            var payload = new byte[ySize + uvSize + uvSize];

            for (uint i = 0; i < ySize; i++) payload[i] = 200;
            for (uint i = 0; i < uvSize; i++) payload[ySize + i] = 90;
            for (uint i = 0; i < uvSize; i++) payload[ySize + uvSize + i] = 190;

            return new SyntheticVideoFrame
            {
                Width = width,
                Height = height,
                StrideY = width,
                StrideU = chromaWidth,
                StrideV = chromaWidth,
                PlaneY = ySize,
                PlaneU = uvSize,
                PlaneV = uvSize,
                Payload = payload
            };
        }

        // Deterministic signed 16-bit little-endian stereo PCM packet.
        internal static byte[] BuildPcmPacket(int packetIndex)
        {
            var pcm = new byte[AudioPacketFrames * AudioChannels * 2];
            int cursor = 0;
            for (int frame = 0; frame < AudioPacketFrames; frame++)
            {
                double phase = 2.0 * Math.PI * (packetIndex * AudioPacketFrames + frame) / 48.0;
                short left = (short)Math.Round(Math.Sin(phase) * (6000 + packetIndex * 1500));
                short right = (short)Math.Round(Math.Cos(phase * 1.5) * (5000 + packetIndex * 1000));
                pcm[cursor++] = (byte)(left & 0xFF);
                pcm[cursor++] = (byte)((left >> 8) & 0xFF);
                pcm[cursor++] = (byte)(right & 0xFF);
                pcm[cursor++] = (byte)((right >> 8) & 0xFF);
            }
            return pcm;
        }
    }
}
