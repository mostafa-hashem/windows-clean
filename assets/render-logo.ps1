$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing

function New-RoundedPath([float]$X, [float]$Y, [float]$Size, [float]$Radius) {
    $path = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $diameter = 2 * $Radius
    $end = $Size - $diameter
    $path.AddArc($X, $Y, $diameter, $diameter, 180, 90)
    $path.AddArc($X + $end, $Y, $diameter, $diameter, 270, 90)
    $path.AddArc($X + $end, $Y + $end, $diameter, $diameter, 0, 90)
    $path.AddArc($X, $Y + $end, $diameter, $diameter, 90, 90)
    $path.CloseFigure()
    return $path
}

function New-Color([string]$Hex) {
    return [System.Drawing.ColorTranslator]::FromHtml("#$Hex")
}

function New-MasterLogo {
    $bitmap = [System.Drawing.Bitmap]::new(512, 512, 'Format32bppArgb')
    $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
    $graphics.SmoothingMode = 'AntiAlias'
    $graphics.ScaleTransform(4, 4)
    $background = New-RoundedPath 5 5 118 27
    $tile = [System.Drawing.RectangleF]::new(5, 5, 118, 118)
    $baseBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
        $tile, (New-Color '263A70'), (New-Color '091429'), 54.0
    )
    $frame = [System.Drawing.Pen]::new((New-Color '56829F'), 1.25)
    $graphics.FillPath($baseBrush, $background)
    $graphics.DrawPath($frame, $background)

    $glass = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $glass.AddLines([System.Drawing.PointF[]]@(
        [System.Drawing.PointF]::new(20, 81), [System.Drawing.PointF]::new(46, 42),
        [System.Drawing.PointF]::new(92, 30), [System.Drawing.PointF]::new(106, 44),
        [System.Drawing.PointF]::new(83, 82), [System.Drawing.PointF]::new(36, 99)
    ))
    $glass.CloseFigure()
    $glassBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
        $glass.GetBounds(), (New-Color '437CAF'), (New-Color '20436C'), 60.0
    )
    $glassEdge = [System.Drawing.Pen]::new((New-Color '76BEE4'), 1.3)
    $glassEdge.LineJoin = 'Round'
    $graphics.FillPath($glassBrush, $glass)
    $graphics.DrawPath($glassEdge, $glass)

    $sweep = [System.Drawing.Drawing2D.GraphicsPath]::new()
    $sweep.StartFigure()
    $sweep.AddBezier(27, 70, 37, 61, 44, 65, 54, 72)
    $sweep.AddBezier(54, 72, 70, 57, 86, 43, 106, 35)
    $sweep.AddBezier(106, 35, 90, 54, 74, 75, 58, 90)
    $sweep.AddBezier(58, 90, 47, 92, 37, 77, 27, 70)
    $sweep.CloseFigure()
    $sweepBrush = [System.Drawing.Drawing2D.LinearGradientBrush]::new(
        $sweep.GetBounds(), (New-Color 'E5FDFF'), (New-Color '46D6DF'), 38.0
    )
    $graphics.FillPath($sweepBrush, $sweep)

    $reflection = [System.Drawing.Pen]::new((New-Color '3D759E'), 1.6)
    $reflection.StartCap = 'Round'
    $reflection.EndCap = 'Round'
    $graphics.DrawBezier($reflection, 63, 104, 79, 100, 94, 93, 102, 85)

    foreach ($resource in @($reflection, $sweepBrush, $sweep, $glassEdge, $glassBrush, $glass, $frame, $baseBrush, $background, $graphics)) {
        $resource.Dispose()
    }
    return $bitmap
}

$master = New-MasterLogo
try {
    $master.Save((Join-Path $PSScriptRoot 'windows-clean.png'), 'Png')
    $sizes = @(16, 20, 24, 32, 40, 48, 64, 128, 256)
    $frames = [System.Collections.Generic.List[byte[]]]::new()
    foreach ($size in $sizes) {
        $image = [System.Drawing.Bitmap]::new($size, $size, 'Format32bppArgb')
        $graphics = [System.Drawing.Graphics]::FromImage($image)
        $stream = [System.IO.MemoryStream]::new()
        try {
            $graphics.InterpolationMode = 'HighQualityBicubic'
            $graphics.PixelOffsetMode = 'HighQuality'
            $graphics.DrawImage($master, 0, 0, $size, $size)
            $image.Save($stream, 'Png')
            $frames.Add($stream.ToArray())
        } finally {
            $graphics.Dispose()
            $image.Dispose()
            $stream.Dispose()
        }
    }
    $file = [System.IO.File]::Create((Join-Path $PSScriptRoot 'windows-clean.ico'))
    $writer = [System.IO.BinaryWriter]::new($file)
    try {
        $writer.Write([uint16]0)
        $writer.Write([uint16]1)
        $writer.Write([uint16]$sizes.Count)
        $offset = 6 + 16 * $sizes.Count
        for ($index = 0; $index -lt $sizes.Count; $index++) {
            $size = $sizes[$index] % 256
            $writer.Write([byte]$size)
            $writer.Write([byte]$size)
            $writer.Write([uint16]0)
            $writer.Write([uint16]1)
            $writer.Write([uint16]32)
            $writer.Write([uint32]$frames[$index].Length)
            $writer.Write([uint32]$offset)
            $offset += $frames[$index].Length
        }
        foreach ($frame in $frames) {
            $writer.Write($frame)
        }
    } finally {
        $writer.Dispose()
    }
} finally {
    $master.Dispose()
}
