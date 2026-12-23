# Compila Instante, le pone el icono y crea el instalador en instalador\salida.
# Con -SoloExe se queda en el programa, sin crear el instalador.
param([switch]$SoloExe)
$ErrorActionPreference = 'Stop'
$raiz = Split-Path $PSScriptRoot
$salida = Join-Path $PSScriptRoot 'salida'
$ico = Join-Path $PSScriptRoot 'instante.ico'
New-Item -ItemType Directory -Force $salida | Out-Null

# --- Compilar ---
$bin = "$env:USERPROFILE\.rustup\toolchains\stable-x86_64-pc-windows-gnu\bin"
if (Test-Path "$bin\cargo.exe") { $env:Path = "$bin;$env:Path"; $env:RUSTC = "$bin\rustc.exe" }
# Sin esto, el .exe publico llevaria dentro rutas con el nombre del usuario.
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=."
# cargo escribe su progreso por stderr, y eso no es un error.
$ErrorActionPreference = 'Continue'
cargo build --release --color never --manifest-path "$raiz\Cargo.toml"
if ($LASTEXITCODE) { throw 'No compila' }
$ErrorActionPreference = 'Stop'
$exe = Join-Path $salida 'instante.exe'
Copy-Item "$raiz\target\release\instante.exe" $exe -Force

$dentro = [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe))
if ($dentro.Contains($env:USERPROFILE)) { throw 'El .exe contiene rutas del usuario' }

# --- Icono: medallon obsidiana con el trebol carmesi de cinco hojas (Black Clover) ---
Add-Type -AssemblyName System.Drawing
$imagenes = foreach ($t in 16, 24, 32, 48, 256) {
    $b = New-Object Drawing.Bitmap $t, $t
    $g = [Drawing.Graphics]::FromImage($b)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'Half'
    $obsidiana = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(0x0E, 0x0B, 0x15))
    $carmesi = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(0xF4, 0x32, 0x58))
    $oro = New-Object Drawing.SolidBrush ([Drawing.Color]::FromArgb(0xF5, 0xCC, 0x5B))
    $aro = New-Object Drawing.Pen ([Drawing.Color]::FromArgb(0xD8, 0x1D, 0x44), [Math]::Max(1.2, $t * 0.075))
    $mrg = [float]($t * 0.05)
    $g.FillEllipse($obsidiana, $mrg, $mrg, $t - 2 * $mrg, $t - 2 * $mrg)
    $g.DrawEllipse($aro, $mrg * 1.3, $mrg * 1.3, $t - 2.6 * $mrg, $t - 2.6 * $mrg)

    $cx = $t / 2.0; $cy = $t / 2.0; $R = $t * 0.37
    for ($k = 0; $k -lt 5; $k++) {
        $st = $g.Save()
        $g.TranslateTransform($cx, $cy)
        $g.RotateTransform($k * 72.0)
        $hoja = New-Object Drawing.Drawing2D.GraphicsPath
        $hoja.StartFigure()
        $hoja.AddBezier(0, -$R * 0.08, -$R * 0.55, -$R * 0.45, -$R * 0.52, -$R * 1.05, 0, -$R * 0.82)
        $hoja.AddBezier(0, -$R * 0.82, $R * 0.52, -$R * 1.05, $R * 0.55, -$R * 0.45, 0, -$R * 0.08)
        $hoja.CloseFigure()
        $g.FillPath($carmesi, $hoja)
        $hoja.Dispose()
        $g.Restore($st)
    }
    $d = [Math]::Max(2.0, $t * 0.14)
    $g.FillEllipse($oro, ($t - $d) / 2, ($t - $d) / 2, $d, $d)

    $aro.Dispose(); $obsidiana.Dispose(); $carmesi.Dispose(); $oro.Dispose()
    $m = New-Object IO.MemoryStream
    $b.Save($m, [Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $b.Dispose()
    [pscustomobject]@{ Lado = $t; Datos = $m.ToArray() }
}
# Un .ico es un indice seguido de las imagenes. Dentro del .exe, el indice
# usa numeros de recurso (2 bytes) en lugar de posiciones (4 bytes).
function New-IconIndex([bool]$ParaExe) {
    $m = New-Object IO.MemoryStream
    $w = New-Object IO.BinaryWriter $m
    $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$imagenes.Count)
    $pos = 6 + 16 * $imagenes.Count
    $n = 1
    foreach ($i in $imagenes) {
        $w.Write([byte]($i.Lado % 256)); $w.Write([byte]($i.Lado % 256))
        $w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]32)
        $w.Write([uint32]$i.Datos.Length)
        if ($ParaExe) { $w.Write([uint16]$n) } else { $w.Write([uint32]$pos) }
        $pos += $i.Datos.Length
        $n++
    }
    , $m.ToArray()
}
$archivo = New-Object IO.MemoryStream
$indice = New-IconIndex $false
$archivo.Write($indice, 0, $indice.Length)
foreach ($i in $imagenes) { $archivo.Write($i.Datos, 0, $i.Datos.Length) }
[IO.File]::WriteAllBytes($ico, $archivo.ToArray())

Add-Type -Name Recursos -Namespace Instante -MemberDefinition @'
[DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern System.IntPtr BeginUpdateResource(string f, bool borrar);
[DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool UpdateResource(System.IntPtr h, System.IntPtr tipo, System.IntPtr id, ushort idioma, byte[] d, int n);
[DllImport("kernel32.dll", CharSet=CharSet.Unicode, SetLastError=true)] public static extern bool EndUpdateResource(System.IntPtr h, bool descartar);
'@
$h = [Instante.Recursos]::BeginUpdateResource($exe, $false)
if ($h -eq [IntPtr]::Zero) { throw 'No se pudo abrir el .exe para poner el icono' }
$n = 1
$bien = $true
foreach ($i in $imagenes) {
    $bien = [Instante.Recursos]::UpdateResource($h, [IntPtr]3, [IntPtr]$n, 0, $i.Datos, $i.Datos.Length) -and $bien
    $n++
}
$indice = New-IconIndex $true
$bien = [Instante.Recursos]::UpdateResource($h, [IntPtr]14, [IntPtr]1, 0, $indice, $indice.Length) -and $bien
# --- Nombre, version y descripcion: lo que sale en Propiedades > Detalles ---
$version = [regex]::Match([IO.File]::ReadAllText("$raiz\Cargo.toml"), '(?m)^version = "([^"]+)"').Groups[1].Value
function New-VersionNode([string]$Clave, [byte[]]$Valor, [bool]$Texto, $Hijos) {
    $m = New-Object IO.MemoryStream
    $w = New-Object IO.BinaryWriter $m
    $largo = if ($Texto) { $Valor.Length / 2 } else { $Valor.Length }
    $w.Write([uint16]0); $w.Write([uint16]$largo); $w.Write([uint16][int]$Texto)
    $w.Write([Text.Encoding]::Unicode.GetBytes($Clave + [char]0))
    while ($m.Length % 4) { $w.Write([byte]0) }
    $w.Write($Valor)
    foreach ($h in $Hijos) {
        while ($m.Length % 4) { $w.Write([byte]0) }
        $w.Write([byte[]]$h)
    }
    $r = $m.ToArray()
    [BitConverter]::GetBytes([uint16]$r.Length).CopyTo($r, 0)
    , $r
}
$v = [version]"$version.0"
$fijo = New-Object IO.MemoryStream
$w = New-Object IO.BinaryWriter $fijo
$alta = [uint32]($v.Major * 65536 + $v.Minor); $baja = [uint32]($v.Build * 65536)
foreach ($n32 in 4277077181, 65536, $alta, $baja, $alta, $baja, 63, 0, 262148, 1, 0, 0, 0) { $w.Write([uint32]$n32) }
$textos = foreach ($c in @('FileDescription', 'Instante: guarda clips de tus partidas'), @('FileVersion', $version),
        @('InternalName', 'instante'), @('OriginalFilename', 'instante.exe'), @('ProductName', 'Instante'), @('ProductVersion', $version)) {
    , (New-VersionNode $c[0] ([Text.Encoding]::Unicode.GetBytes($c[1] + [char]0)) $true @())
}
$nada = New-Object byte[] 0
$tabla = New-VersionNode '0C0A04B0' $nada $true $textos
$info = New-VersionNode 'StringFileInfo' $nada $true (, $tabla)
$idioma = New-VersionNode 'Translation' ([byte[]](0x0A, 0x0C, 0xB0, 0x04)) $false @()
$var = New-VersionNode 'VarFileInfo' $nada $true (, $idioma)
$todo = New-VersionNode 'VS_VERSION_INFO' $fijo.ToArray() $false @($info, $var)
$bien = [Instante.Recursos]::UpdateResource($h, [IntPtr]16, [IntPtr]1, 0, $todo, $todo.Length) -and $bien
$bien = [Instante.Recursos]::EndUpdateResource($h, $false) -and $bien
if (-not $bien) { throw 'No se pudo poner el icono y la version' }
if ($SoloExe) { $exe; return }

# --- Instalador ---
$iscc = Get-ChildItem "$env:LOCALAPPDATA\Programs\Inno Setup*\ISCC.exe", "${env:ProgramFiles(x86)}\Inno Setup*\ISCC.exe" -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $iscc) { throw 'Falta Inno Setup: https://jrsoftware.org/isdl.php' }
& $iscc.FullName /Qp "/DVersion=$version" "$PSScriptRoot\instante.iss"
if ($LASTEXITCODE) { throw 'Inno Setup fallo' }
$final = "$salida\Instalar-Instante.exe"
'{0} | {1:N2} MB' -f $final, ((Get-Item $final).Length / 1MB)
'SHA256: ' + (Get-FileHash $final).Hash
