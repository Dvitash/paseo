# Precompiles GPUI's Direct3D 11 shaders for cross-built Windows releases.
# gpui's build.rs runs fxc.exe only when the build host is Windows, so a Linux cross build
# would ship no shaders. This produces the same OUT_DIR/shaders_bytes.rs that build.rs writes,
# with the d3dcompiler_47.dll that every Windows install carries (the compiler fxc.exe wraps).
# Usage: shaders.ps1 -Gpui <gpui crate dir> -Out <file.rs>
param([Parameter(Mandatory)][string]$Gpui, [Parameter(Mandatory)][string]$Out)
$ErrorActionPreference = 'Stop'

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
[ComImport, Guid("8BA5FB08-5195-40e2-AC58-0D989C3A0102"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
public interface ID3DBlob {
    [PreserveSig] IntPtr GetBufferPointer();
    [PreserveSig] UIntPtr GetBufferSize();
}
public static class PaseoD3D {
    [DllImport("d3dcompiler_47.dll", CharSet = CharSet.Unicode)]
    static extern int D3DCompileFromFile(string file, IntPtr defines, IntPtr include,
        [MarshalAs(UnmanagedType.LPStr)] string entry, [MarshalAs(UnmanagedType.LPStr)] string target,
        uint flags1, uint flags2, out ID3DBlob code, out ID3DBlob errors);
    static byte[] Bytes(ID3DBlob blob) {
        var data = new byte[(int)blob.GetBufferSize().ToUInt64()];
        Marshal.Copy(blob.GetBufferPointer(), data, 0, data.Length);
        return data;
    }
    public static byte[] Compile(string file, string entry, string target) {
        ID3DBlob code, errors;
        // D3D_COMPILE_STANDARD_FILE_INCLUDE resolves #include next to the file; 1 << 15 is /O3.
        int hr = D3DCompileFromFile(file, IntPtr.Zero, (IntPtr)1, entry, target, 1u << 15, 0, out code, out errors);
        if (hr < 0) {
            string message = errors == null ? "" : System.Text.Encoding.ASCII.GetString(Bytes(errors));
            throw new Exception(string.Format("{0} {1}: 0x{2:X8} {3}", entry, target, hr, message));
        }
        return Bytes(code);
    }
}
'@

$windows = Join-Path (Resolve-Path -LiteralPath $Gpui) 'src\platform\windows'
$units = @('quad', 'shadow', 'path_rasterization', 'path_sprite', 'underline', 'monochrome_sprite', 'polychrome_sprite' |
    ForEach-Object { @{ Module = $_; File = 'shaders.hlsl' } }) + @{ Module = 'emoji_rasterization'; File = 'color_text_raster.hlsl' }
$text = [Text.StringBuilder]::new()
foreach ($unit in $units) {
    foreach ($stage in @{ Entry = 'vertex'; Name = 'VERTEX'; Target = 'vs_4_1' }, @{ Entry = 'fragment'; Name = 'FRAGMENT'; Target = 'ps_4_1' }) {
        $bytes = [PaseoD3D]::Compile((Join-Path $windows $unit.File), "$($unit.Module)_$($stage.Entry)", $stage.Target)
        $list = ($bytes | ForEach-Object { '0x{0:x2}' -f $_ }) -join ', '
        [void]$text.Append("const $($unit.Module.ToUpperInvariant())_$($stage.Name)_BYTES: &[u8] = &[$list];`n")
    }
}
[IO.File]::WriteAllText($Out, $text.ToString(), [Text.UTF8Encoding]::new($false))
