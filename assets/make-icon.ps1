<#
.SYNOPSIS
  Rebuild assets\wixen.ico from assets\wixen-ico.svg (run it again when the icon changes).

.DESCRIPTION
  The icon holds the logo at the sizes Windows asks for (tray, taskbar, Explorer, at every
  scaling): 32-bit bitmaps with alpha up to 128 px, PNG for 256 px, the usual .ico layout.
  The SVG is rasterized at 512 px by Microsoft Edge (headless), then scaled down.
#>
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

$source = Join-Path $PSScriptRoot 'wixen-ico.svg'
$target = Join-Path $PSScriptRoot 'wixen.ico'
$sizes = 16, 20, 24, 32, 40, 48, 64, 96, 128, 256

function Resize-Logo([System.Drawing.Image]$Logo, [int]$Size) {
    $bitmap = New-Object System.Drawing.Bitmap $Size, $Size, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bitmap)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $g.DrawImage($Logo, 0, 0, $Size, $Size)
    $g.Dispose()
    return $bitmap
}

# An icon image as a DIB: BITMAPINFOHEADER (height doubled: colour + mask), BGRA rows bottom-up,
# then the 1-bit AND mask (all zero: the alpha channel says what is transparent).
function ConvertTo-IconDib([System.Drawing.Bitmap]$Bitmap) {
    $size = $Bitmap.Width
    $rect = New-Object System.Drawing.Rectangle 0, 0, $size, $size
    $data = $Bitmap.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly,
        [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $pixels = New-Object byte[] ($data.Stride * $size)
    [System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $pixels, 0, $pixels.Length)
    $Bitmap.UnlockBits($data)
    $maskStride = [int]([math]::Ceiling($size / 32) * 4)
    $ms = New-Object System.IO.MemoryStream
    $w = New-Object System.IO.BinaryWriter $ms
    $w.Write([uint32]40); $w.Write([int32]$size); $w.Write([int32]($size * 2))
    $w.Write([uint16]1); $w.Write([uint16]32); $w.Write([uint32]0)
    $w.Write([uint32]($pixels.Length + $maskStride * $size))
    $w.Write([int32]0); $w.Write([int32]0); $w.Write([uint32]0); $w.Write([uint32]0)
    for ($y = $size - 1; $y -ge 0; $y--) { $w.Write($pixels, $y * $data.Stride, $size * 4) }
    $w.Write((New-Object byte[] ($maskStride * $size)))
    $w.Flush()
    # (The comma keeps PowerShell from unrolling the array into single bytes.)
    return , $ms.ToArray()
}

$edge = "${env:ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe"
$raster = Join-Path ([IO.Path]::GetTempPath()) 'wixen-ico.png'
Remove-Item $raster -ErrorAction SilentlyContinue
$edgeProfile = Join-Path ([IO.Path]::GetTempPath()) 'wixen-ico-edge'
& $edge --headless --disable-gpu --hide-scrollbars --force-device-scale-factor=1 `
    --default-background-color=00000000 --window-size=512,512 "--user-data-dir=$edgeProfile" `
    "--screenshot=$raster" ([Uri]$source).AbsoluteUri | Out-Null
if (-not (Test-Path $raster)) { throw "Edge did not render $source" }
$logo = [System.Drawing.Image]::FromFile($raster)
$images = foreach ($size in $sizes) {
    $bitmap = Resize-Logo $logo $size
    if ($size -ge 256) {
        $png = New-Object System.IO.MemoryStream
        $bitmap.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
        , $png.ToArray()
    } else {
        , (ConvertTo-IconDib $bitmap)
    }
    $bitmap.Dispose()
}
$logo.Dispose()
Remove-Item $raster

# ICONDIR, then one ICONDIRENTRY per image, then the image data.
$out = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $out
$w.Write([uint16]0)              # reserved
$w.Write([uint16]1)              # type: icon
$w.Write([uint16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $dim = if ($sizes[$i] -ge 256) { 0 } else { $sizes[$i] }   # 0 means 256
    $w.Write([byte]$dim)         # width
    $w.Write([byte]$dim)         # height
    $w.Write([byte]0)            # palette size
    $w.Write([byte]0)            # reserved
    $w.Write([uint16]1)          # colour planes
    $w.Write([uint16]32)         # bits per pixel
    $w.Write([uint32]$images[$i].Length)
    $w.Write([uint32]$offset)
    $offset += $images[$i].Length
}
foreach ($image in $images) { $w.Write($image) }
$w.Flush()
[IO.File]::WriteAllBytes($target, $out.ToArray())
Write-Host "$target written ($($sizes -join ', ') px)"
