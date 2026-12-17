using System;
using System.ComponentModel;
using System.Collections.Generic;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;

public static class WorkingSetSnapshot {
    [DllImport("psapi.dll", SetLastError = true)]
    static extern bool QueryWorkingSet(IntPtr process, [Out] IntPtr[] pages, int bytes);

    [DllImport("psapi.dll", CharSet = CharSet.Unicode)]
    static extern int GetMappedFileName(IntPtr process, IntPtr address, StringBuilder path, int length);

    public static Dictionary<string, long> Detail(IntPtr process, long imageBase, string path) {
        var sections = new Dictionary<string, long[]>();
        using (var reader = new BinaryReader(File.OpenRead(path))) {
            reader.BaseStream.Position = 0x3c;
            int pe = reader.ReadInt32();
            reader.BaseStream.Position = pe + 6;
            int count = reader.ReadUInt16();
            reader.BaseStream.Position = pe + 20;
            int optionalHeaderLength = reader.ReadUInt16();
            reader.BaseStream.Position = pe + 24 + optionalHeaderLength;
            for (int section = 0; section < count; section++) {
                long start = reader.BaseStream.Position;
                string name = Encoding.ASCII.GetString(reader.ReadBytes(8)).TrimEnd('\0');
                uint virtualSize = reader.ReadUInt32();
                uint address = reader.ReadUInt32();
                uint rawSize = reader.ReadUInt32();
                sections.Add(name, new long[] { address, (long)address + Math.Max(virtualSize, rawSize) });
                reader.BaseStream.Position = start + 40;
            }
        }

        var pages = new IntPtr[65536];
        while (!QueryWorkingSet(process, pages, checked(pages.Length * IntPtr.Size))) {
            int error = Marshal.GetLastWin32Error();
            if (error != 122 && error != 24) throw new Win32Exception(error);
            pages = new IntPtr[checked(pages.Length * 2)];
        }

        var totals = new Dictionary<string, long>(StringComparer.OrdinalIgnoreCase);
        var mappedPath = new StringBuilder(2048);
        for (int i = 1; i <= pages[0].ToInt64(); i++) {
            long flags = pages[i].ToInt64();
            long address = flags & ~0xfffL;
            string area = "(private)";
            if ((flags & 0x100) != 0) {
                // Shared means shareable, including file-backed pages that currently have one owner.
                area = GetMappedFileName(process, new IntPtr(address), mappedPath, mappedPath.Capacity) != 0
                    ? Path.GetFileName(mappedPath.ToString()) : "(shareable, unnamed)";
                if (string.Equals(area, Path.GetFileName(path), StringComparison.OrdinalIgnoreCase)) {
                    area = "Image (headers)";
                    long offset = address - imageBase;
                    foreach (var section in sections) {
                        if (offset >= section.Value[0] && offset < section.Value[1]) {
                            area = "Image " + section.Key;
                            break;
                        }
                    }
                }
            }
            long bytes;
            totals.TryGetValue(area, out bytes);
            totals[area] = bytes + Environment.SystemPageSize;
        }
        return totals;
    }
}
