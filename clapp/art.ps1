# Draws the clapp's icon and banner (assets/icon.png, assets/banner.png). Run it again after changing the drawing.
Add-Type -AssemblyName System.Drawing
$assets = Join-Path $PSScriptRoot 'assets'
[void][IO.Directory]::CreateDirectory($assets)

function New-Color([string]$hex, [int]$alpha = 255) { [Drawing.Color]::FromArgb($alpha, [Drawing.ColorTranslator]::FromHtml($hex)) }

function New-RoundRect([single]$x, [single]$y, [single]$w, [single]$h, [single]$r) {
    $p = New-Object Drawing.Drawing2D.GraphicsPath
    $d = 2 * $r
    $p.AddArc($x, $y, $d, $d, 180, 90); $p.AddArc($x + $w - $d, $y, $d, $d, 270, 90)
    $p.AddArc($x + $w - $d, $y + $h - $d, $d, $d, 0, 90); $p.AddArc($x, $y + $h - $d, $d, $d, 90, 90)
    $p.CloseFigure(); , $p
}

function Add-Shape($g, $path, $color) { $b = New-Object Drawing.SolidBrush $color; $g.FillPath($b, $path); $b.Dispose(); $path.Dispose() }

# A page, 100 x 130 units, with a highlighted line, at scale $s with its top left at the origin.
function Add-Page($g, [single]$s, [bool]$marked) {
    foreach ($i in 8..1) { Add-Shape $g (New-RoundRect (-$i * $s * .5) ($i * $s * .6) ((100 + $i) * $s) ((130 + $i) * $s) (8 * $s)) (New-Color '#0B1030' 9) }
    $fold = 26
    $page = New-Object Drawing.Drawing2D.GraphicsPath
    $page.AddArc(0, 0, 16 * $s, 16 * $s, 180, 90)
    $page.AddLine(8 * $s, 0, (100 - $fold) * $s, 0)
    $page.AddLine((100 - $fold) * $s, 0, 100 * $s, $fold * $s)
    $page.AddArc(84 * $s, 114 * $s, 16 * $s, 16 * $s, 0, 90)
    $page.AddArc(0, 114 * $s, 16 * $s, 16 * $s, 90, 90)
    $page.CloseFigure()
    Add-Shape $g $page (New-Color '#FFFFFF')
    $corner = New-Object Drawing.Drawing2D.GraphicsPath
    $corner.AddPolygon([Drawing.PointF[]]@(
        (New-Object Drawing.PointF ((100 - $fold) * $s), 0), (New-Object Drawing.PointF (100 * $s), ($fold * $s)), (New-Object Drawing.PointF ((100 - $fold) * $s), ($fold * $s))))
    Add-Shape $g $corner (New-Color '#C9D2F2')
    if ($marked) { Add-Shape $g (New-RoundRect (11 * $s) (53 * $s) (70 * $s) (19 * $s) (4 * $s)) (New-Color '#FFD23F') }
    $y = 24
    foreach ($w in 46, 72, 60, 72, 50) {
        $dark = $marked -and $y -eq 58
        Add-Shape $g (New-RoundRect (15 * $s) ($y * $s) ($w * $s) (9 * $s) (4.5 * $s)) (New-Color $(if ($dark) { '#1E2A66' } else { '#AEB9DE' }))
        $y += 17
    }
}

function New-Canvas([int]$w, [int]$h) {
    $bmp = New-Object Drawing.Bitmap $w, $h
    $g = [Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'; $g.PixelOffsetMode = 'HighQuality'
    $bmp, $g
}

# The icon.
$bmp, $g = New-Canvas 1024 1024
$back = New-RoundRect 0 0 1024 1024 230
$fill = New-Object Drawing.Drawing2D.LinearGradientBrush (New-Object Drawing.Point 0, 0), (New-Object Drawing.Point 1024, 1024), (New-Color '#4F6BFF'), (New-Color '#2A1F8F')
$g.FillPath($fill, $back)
$g.TranslateTransform(236, 168); Add-Page $g 5.3 $true
$g.Dispose(); $bmp.Save((Join-Path $assets 'icon.png')); $bmp.Dispose()

# The banner: quiet on the left, where the launcher writes the name.
$bmp, $g = New-Canvas 3440 512
$fill = New-Object Drawing.Drawing2D.LinearGradientBrush (New-Object Drawing.Point 0, 0), (New-Object Drawing.Point 3500, 0), (New-Color '#1A1663'), (New-Color '#4F6BFF')
$g.FillRectangle($fill, 0, 0, 3440, 512)
$pages = @(1500, 150, -9, 2.3, $false), @(1850, 60, 5, 2.9, $false), @(2240, 48, -4, 3.4, $true), @(2700, 80, 8, 2.8, $false), @(3060, 130, -6, 2.4, $true)
foreach ($p in $pages) {
    $g.ResetTransform(); $g.TranslateTransform($p[0], $p[1]); $g.RotateTransform($p[2]); Add-Page $g $p[3] $p[4]
}
$g.Dispose(); $bmp.Save((Join-Path $assets 'banner.png')); $bmp.Dispose()
