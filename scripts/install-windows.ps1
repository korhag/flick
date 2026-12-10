[CmdletBinding()]
param(
    [string]$Runtime = 'C:\msys64\ucrt64',
    [string]$Build = (Join-Path $PSScriptRoot '..\target\release\flick.exe'),
    [switch]$RegisterOnly,
    [switch]$OpenSettings
)

$ErrorActionPreference = 'Stop'
$installRoot = Join-Path $env:LOCALAPPDATA 'Programs\Flick'
$bin = Join-Path $installRoot 'bin'
$executable = Join-Path $bin 'flick.exe'
$extensions = @('.jpg', '.jpeg', '.png', '.gif', '.webp', '.bmp', '.tif', '.tiff')

if (-not $RegisterOnly) {
    $updater = Join-Path (Split-Path -Parent $Build) 'flick-updater.exe'
    $required = @(
        $Build,
        $updater,
        (Join-Path $Runtime 'bin\libgtk-4-1.dll'),
        (Join-Path $Runtime 'bin\gdk-pixbuf-query-loaders.exe'),
        (Join-Path $Runtime 'bin\jpegtran.exe'),
        (Join-Path $Runtime 'lib\gdk-pixbuf-2.0\2.10.0\loaders\libpixbufloader-webp.dll')
    )
    foreach ($path in $required) {
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
            throw "Missing required file: $path"
        }
    }

    $running = Get-Process -Name flick -ErrorAction SilentlyContinue | Where-Object {
        try { $_.Path -eq $executable } catch { $false }
    }
    if ($running) { throw 'Close the installed Flick windows before reinstalling.' }

    New-Item -ItemType Directory -Path $bin -Force | Out-Null
    Get-ChildItem -LiteralPath (Join-Path $Runtime 'bin') -Filter '*.dll' -File | Copy-Item -Destination $bin -Force
    foreach ($name in @('gdk-pixbuf-query-loaders.exe', 'jpegtran.exe', 'gst-launch-1.0.exe', 'gst-plugin-scanner.exe')) {
        $source = Join-Path $Runtime "bin\$name"
        if (Test-Path -LiteralPath $source -PathType Leaf) { Copy-Item -LiteralPath $source -Destination $bin -Force }
    }
    foreach ($relative in @('lib\gdk-pixbuf-2.0', 'lib\gtk-4.0', 'lib\gstreamer-1.0', 'lib\gio', 'libexec\gstreamer-1.0', 'share\icons', 'share\gtk-4.0', 'share\glib-2.0\schemas', 'share\mime')) {
        $source = Join-Path $Runtime $relative
        if (Test-Path -LiteralPath $source -PathType Container) {
            $destination = Join-Path $installRoot $relative
            New-Item -ItemType Directory -Path $destination -Force | Out-Null
            Copy-Item -Path (Join-Path $source '*') -Destination $destination -Recurse -Force
        }
    }
    Copy-Item -LiteralPath $updater -Destination $bin -Force
    Copy-Item -LiteralPath $Build -Destination $executable -Force

    # Record the installed absolute paths because the loader cache contains paths.
    $loaderDir = Join-Path $installRoot 'lib\gdk-pixbuf-2.0\2.10.0\loaders'
    $loaders = @(Get-ChildItem -LiteralPath $loaderDir -Filter '*.dll' -File | ForEach-Object { $_.FullName })
    $cache = & (Join-Path $bin 'gdk-pixbuf-query-loaders.exe') @loaders
    if ($LASTEXITCODE -ne 0) { throw 'Could not generate the installed image loader cache.' }
    [System.IO.File]::WriteAllLines((Join-Path (Split-Path $loaderDir) 'loaders.cache'), [string[]]$cache, [System.Text.UTF8Encoding]::new($false))

    # Windows accepts a PNG-compressed image inside an ICO file.
    $png = [System.IO.File]::ReadAllBytes((Join-Path $PSScriptRoot '..\assets\icons\hicolor\256x256\apps\io.github.flick.Viewer.png'))
    $icon = Join-Path $installRoot 'flick.ico'
    $stream = [System.IO.File]::Create($icon)
    try {
        $writer = [System.IO.BinaryWriter]::new($stream)
        $writer.Write([uint16]0); $writer.Write([uint16]1); $writer.Write([uint16]1)
        $writer.Write([byte]0); $writer.Write([byte]0); $writer.Write([byte]0); $writer.Write([byte]0)
        $writer.Write([uint16]1); $writer.Write([uint16]32); $writer.Write([uint32]$png.Length); $writer.Write([uint32]22)
        $writer.Write($png)
    } finally { $stream.Dispose() }

    $programs = [Environment]::GetFolderPath('Programs')
    $shortcut = (New-Object -ComObject WScript.Shell).CreateShortcut((Join-Path $programs 'Flick.lnk'))
    $shortcut.TargetPath = $executable
    $shortcut.WorkingDirectory = $installRoot
    $shortcut.IconLocation = $icon
    $shortcut.Save()
    Write-Host "Installed Flick at $executable"
    Write-Host 'After verifying the installed app and image formats, run this script with -RegisterOnly.'
}

if ($RegisterOnly) {
    if (-not (Test-Path -LiteralPath $executable -PathType Leaf)) { throw 'Install Flick before registering it.' }
    $capabilities = 'HKCU:\Software\Flick\Capabilities'
    $associations = Join-Path $capabilities 'FileAssociations'
    $progId = 'HKCU:\Software\Classes\Flick.Image'
    $application = 'HKCU:\Software\Classes\Applications\flick.exe'
    New-Item -Path $capabilities, $associations, "$progId\shell\open\command", "$progId\DefaultIcon", "$application\shell\open\command", "$application\DefaultIcon", "$application\SupportedTypes", 'HKCU:\Software\RegisteredApplications' -Force | Out-Null
    Set-ItemProperty -Path $capabilities -Name ApplicationName -Value 'Flick'
    Set-ItemProperty -Path $capabilities -Name ApplicationDescription -Value 'View images with Flick.'
    Set-ItemProperty -Path 'HKCU:\Software\RegisteredApplications' -Name Flick -Value 'Software\Flick\Capabilities'
    Set-Item -Path $progId -Value 'Flick image'
    Set-ItemProperty -Path $progId -Name FriendlyAppName -Value 'Flick'
    Set-Item -Path "$progId\shell\open\command" -Value ('"{0}" "%1"' -f $executable)
    Set-Item -Path "$progId\DefaultIcon" -Value ('"{0}"' -f (Join-Path $installRoot 'flick.ico'))
    Set-ItemProperty -Path $application -Name FriendlyAppName -Value 'Flick'
    Set-Item -Path "$application\shell\open\command" -Value ('"{0}" "%1"' -f $executable)
    Set-Item -Path "$application\DefaultIcon" -Value ('"{0}"' -f (Join-Path $installRoot 'flick.ico'))
    foreach ($extension in $extensions) {
        Set-ItemProperty -Path $associations -Name $extension -Value 'Flick.Image'
        New-ItemProperty -Path "$application\SupportedTypes" -Name $extension -Value '' -PropertyType String -Force | Out-Null
        $openWith = "HKCU:\Software\Classes\$extension\OpenWithProgids"
        New-Item -Path $openWith -Force | Out-Null
        New-ItemProperty -Path $openWith -Name 'Flick.Image' -Value '' -PropertyType String -Force | Out-Null
    }
    if (-not ('FlickShellNotify' -as [type])) {
        Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public static class FlickShellNotify { [DllImport("shell32.dll")] public static extern void SHChangeNotify(uint e, uint f, IntPtr a, IntPtr b); }'
    }
    [FlickShellNotify]::SHChangeNotify(0x08000000, 0, [IntPtr]::Zero, [IntPtr]::Zero)
    Write-Host 'Registered Flick as an image viewer for the current user.'
}

if ($OpenSettings) { Start-Process 'ms-settings:defaultapps?registeredAppUser=Flick' }
