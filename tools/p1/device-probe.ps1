#requires -Version 7.0
# P1 P0 preflight: device-only probe of the physical adapter. It creates a
# D3D12 device with the Debug Layer and GPU-based validation requested, and
# then only queries it:
#   - adapter identity (DXGI GetDesc1, and the device's own LUID);
#   - InfoQueue / InfoQueue1 (message callback) / DebugDevice availability;
#   - the feature capabilities the synthetic fixtures depend on.
# It creates no command queue, allocator, list or resource, and submits
# nothing: this is not a GPU workload.
#
#   pwsh -NoProfile -File tools/p1/device-probe.ps1 [-VendorId 10DE] [-DeviceId 2488]
param(
    [ValidatePattern('^[0-9A-Fa-f]{4}$')][string]$VendorId = '10DE',
    [ValidatePattern('^[0-9A-Fa-f]{4}$')][string]$DeviceId = '2488'
)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Text;
public static class P1Device {
    [DllImport("dxgi.dll")] static extern int CreateDXGIFactory1(ref Guid riid, out IntPtr f);
    [DllImport("d3d12.dll")] static extern int D3D12GetDebugInterface(ref Guid riid, out IntPtr p);
    [DllImport("d3d12.dll")] static extern int D3D12CreateDevice(IntPtr adapter, int level, ref Guid riid, out IntPtr dev);

    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int QI(IntPtr t, ref Guid riid, out IntPtr p);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate uint Rel(IntPtr t);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int EnumAdapters1(IntPtr t, uint i, out IntPtr a);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int GetDesc1(IntPtr t, IntPtr desc);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate void VoidCall(IntPtr t);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate void SetBool(IntPtr t, int on);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate int CheckFeature(IntPtr t, int feature, IntPtr data, uint size);
    [UnmanagedFunctionPointer(CallingConvention.StdCall)] delegate IntPtr GetLuid(IntPtr t, out long luid);

    static T Slot<T>(IntPtr o, int i) { IntPtr vt = Marshal.ReadIntPtr(o); return Marshal.GetDelegateForFunctionPointer<T>(Marshal.ReadIntPtr(vt, i * IntPtr.Size)); }
    static void Release(IntPtr o) { if (o != IntPtr.Zero) Slot<Rel>(o, 2)(o); }
    static string Hr(int hr) { return "0x" + hr.ToString("X8"); }
    static bool Has(IntPtr o, string iid) { var g = new Guid(iid); IntPtr p; int hr = Slot<QI>(o, 0)(o, ref g, out p); Release(p); return hr == 0; }
    static int[] Feature(IntPtr dev, int feature, int words, int first = 0) {
        IntPtr buf = Marshal.AllocHGlobal(words * 4);
        try {
            for (int i = 0; i < words; i++) Marshal.WriteInt32(buf, i * 4, 0);
            Marshal.WriteInt32(buf, 0, first);
            int hr = Slot<CheckFeature>(dev, 13)(dev, feature, buf, (uint)(words * 4));
            if (hr != 0) return null;
            var r = new int[words]; for (int i = 0; i < words; i++) r[i] = Marshal.ReadInt32(buf, i * 4); return r;
        } finally { Marshal.FreeHGlobal(buf); }
    }

    public static string Run(uint vendor, uint device) {
        var o = new StringBuilder();
        var gf = new Guid("770aae78-f26f-4dba-a829-253c83d1b387");
        IntPtr factory; int hr = CreateDXGIFactory1(ref gf, out factory);
        if (hr != 0) return "FAIL CreateDXGIFactory1 " + Hr(hr);
        IntPtr chosen = IntPtr.Zero; long chosenLuid = 0; IntPtr desc = Marshal.AllocHGlobal(512);
        try {
            for (uint i = 0; ; i++) {
                IntPtr a; if (Slot<EnumAdapters1>(factory, 12)(factory, i, out a) != 0) break;
                Slot<GetDesc1>(a, 10)(a, desc);
                string name = Marshal.PtrToStringUni(desc);
                uint v = (uint)Marshal.ReadInt32(desc, 256), d = (uint)Marshal.ReadInt32(desc, 260), sub = (uint)Marshal.ReadInt32(desc, 264), rev = (uint)Marshal.ReadInt32(desc, 268);
                long ded = Marshal.ReadInt64(desc, 272);
                uint lo = (uint)Marshal.ReadInt32(desc, 296); int high = Marshal.ReadInt32(desc, 300); uint flags = (uint)Marshal.ReadInt32(desc, 304);
                long luid = ((long)(uint)high << 32) | lo;
                o.AppendLine(string.Format("ADAPTER index={0} vendor={1:X4} device={2:X4} subsys={3:X8} rev={4} luid={5:X16} software={6} dedicated_mib={7} name={8}", i, v, d, sub, rev, luid, (flags & 2) != 0, ded >> 20, name));
                if (chosen == IntPtr.Zero && v == vendor && d == device && (flags & 2) == 0) { chosen = a; chosenLuid = luid; } else Release(a);
            }
        } finally { Marshal.FreeHGlobal(desc); }
        if (chosen == IntPtr.Zero) { Release(factory); return o + "FAIL no physical adapter " + vendor.ToString("X4") + ":" + device.ToString("X4"); }

        var gd1 = new Guid("affaa4ca-63fe-4d8e-b8ad-159000af4304");
        IntPtr debug1; hr = D3D12GetDebugInterface(ref gd1, out debug1);
        o.AppendLine("ID3D12Debug1 " + Hr(hr));
        if (hr == 0) { Slot<VoidCall>(debug1, 3)(debug1); Slot<SetBool>(debug1, 4)(debug1, 1); o.AppendLine("EnableDebugLayer + SetEnableGPUBasedValidation(TRUE) called"); }
        var gdev = new Guid("189819f1-1db6-4b57-be54-1821339b85f7");
        IntPtr dev; hr = D3D12CreateDevice(chosen, 0xc000, ref gdev, out dev);
        o.AppendLine("D3D12CreateDevice(FL 12_0, chosen adapter) " + Hr(hr));
        if (hr == 0) {
            long devLuid; Slot<GetLuid>(dev, 43)(dev, out devLuid);
            o.AppendLine(string.Format("DEVICE luid={0:X16} matches_adapter={1}", devLuid, devLuid == chosenLuid));
            o.AppendLine("ID3D12InfoQueue " + Has(dev, "0742a90b-c387-483f-b946-30a7e4e61458"));
            o.AppendLine("ID3D12InfoQueue1 (message callback) " + Has(dev, "2852dd88-b484-4c0c-b6b1-67168500e600"));
            o.AppendLine("ID3D12DebugDevice " + Has(dev, "3febd6dd-4973-4787-8194-e45f9e28923e"));
            o.AppendLine("ID3D12DebugDevice1 " + Has(dev, "a9b71770-d099-4a65-a698-3dee10020f88"));
            o.AppendLine("ID3D12DeviceRemovedExtendedData " + Has(dev, "98931d33-5ae8-4791-aa3c-1a73a2934e71"));
            o.AppendLine("ID3D12Device5 " + Has(dev, "8b4f173b-2fea-4b80-8f58-4307191ab95d"));
            var op = Feature(dev, 0, 15);
            if (op != null) o.AppendLine(string.Format("OPTIONS ResourceBindingTier={0} TiledResourcesTier={1} TypedUAVLoadAdditionalFormats={2} ResourceHeapTier={3}", op[4], op[3], op[6], op[14]));
            var o3 = Feature(dev, 21, 5);
            if (o3 != null) o.AppendLine("OPTIONS3 CastingFullyTypedFormatSupported=" + o3[1]);
            var o19 = Feature(dev, 48, 10);
            o.AppendLine(o19 != null ? string.Format("OPTIONS19 AnisoFilterWithPointMipSupported={0} MaxSamplerDescriptorHeapSize={1} MaxViewDescriptorHeapSize={2}", o19[5], (uint)o19[6], (uint)o19[8]) : "OPTIONS19 not supported by this runtime/driver");
            foreach (var f in new[] { new { n = "R8G8B8A8_UNORM", v = 28 }, new { n = "R8G8B8A8_UNORM_SRGB", v = 29 }, new { n = "R32_FLOAT", v = 41 }, new { n = "R16G16B16A16_FLOAT", v = 10 }, new { n = "R32G32B32A32_FLOAT", v = 2 }, new { n = "R11G11B10_FLOAT", v = 26 }, new { n = "R10G10B10A2_UNORM", v = 24 } }) {
                var fs = Feature(dev, 3, 3, f.v);
                if (fs == null) { o.AppendLine("FORMAT " + f.n + " query failed"); continue; }
                o.AppendLine(string.Format("FORMAT {0} support1={1:X8} support2={2:X8} uav_typed_load={3} uav_typed_store={4}", f.n, fs[1], fs[2], (fs[2] & 0x40) != 0, (fs[2] & 0x80) != 0));
            }
            Release(dev);
        }
        Release(debug1); Release(chosen); Release(factory);
        o.AppendLine("no command queue, allocator, list or resource was created; nothing was submitted");
        return o.ToString();
    }
}
'@
[P1Device]::Run([Convert]::ToUInt32($VendorId, 16), [Convert]::ToUInt32($DeviceId, 16))
