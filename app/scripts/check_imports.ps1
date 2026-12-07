<#
.SYNOPSIS
Reads the DLL imports of Windows programs and fails when one needs the Visual C++ runtime.

.DESCRIPTION
A clean Windows 11 has no VCRUNTIME140.dll, so a program that imports it doesn't start there. GitHub's Windows
runners have the redistributable installed, so only the import table shows the problem. Programs link the C
runtime statically (app/.cargo/config.toml). This reads the import and delay-import tables of each file and
refuses VCRUNTIME*.dll, MSVCP*.dll and api-ms-win-crt-*.dll.

.EXAMPLE
pwsh app/scripts/check_imports.ps1 -Path app/target/release/td-app.exe, app/target/release/td-msi-startup.exe
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string[]]$Path
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$forbidden = '^(vcruntime\d+.*|msvcp\d+.*|api-ms-win-crt-.*)\.dll$'

function Read-Imports([string]$File) {
    $bytes = [IO.File]::ReadAllBytes($File)
    $pe = [BitConverter]::ToInt32($bytes, 0x3c)
    if ([Text.Encoding]::ASCII.GetString($bytes, $pe, 4) -ne "PE`0`0") { throw "$File is not a Windows program." }
    $sections = [BitConverter]::ToUInt16($bytes, $pe + 6)
    $optionalSize = [BitConverter]::ToUInt16($bytes, $pe + 20)
    $optional = $pe + 24
    $magic = [BitConverter]::ToUInt16($bytes, $optional)
    # The data directories start 96 bytes into a PE32 optional header and 112 bytes into a PE32+ one.
    $directories = $optional + $(if ($magic -eq 0x20b) { 112 } elseif ($magic -eq 0x10b) { 96 } else { throw "$File has an unknown optional header." })
    $sectionTable = $optional + $optionalSize
    function Get-Offset([uint32]$Rva) {
        for ($i = 0; $i -lt $sections; $i++) {
            $entry = $sectionTable + 40 * $i
            $virtualSize = [BitConverter]::ToUInt32($bytes, $entry + 8)
            $virtualAddress = [BitConverter]::ToUInt32($bytes, $entry + 12)
            $rawSize = [BitConverter]::ToUInt32($bytes, $entry + 16)
            $rawPointer = [BitConverter]::ToUInt32($bytes, $entry + 20)
            if ($Rva -ge $virtualAddress -and $Rva -lt $virtualAddress + [Math]::Max($virtualSize, $rawSize)) {
                return [int]($Rva - $virtualAddress + $rawPointer)
            }
        }
        throw "$File has an address outside its sections."
    }
    function Get-Name([uint32]$Rva) {
        $start = Get-Offset $Rva
        $end = [Array]::IndexOf($bytes, [byte]0, $start)
        [Text.Encoding]::ASCII.GetString($bytes, $start, $end - $start)
    }
    $names = [Collections.Generic.List[string]]::new()
    # Directory 1 holds 20-byte import descriptors, the name RVA at offset 12. Directory 13 holds 32-byte
    # delay-load descriptors, the name RVA at offset 4. Both lists end with an all-zero entry.
    foreach ($table in @(@{ Index = 1; Size = 20; Name = 12 }, @{ Index = 13; Size = 32; Name = 4 })) {
        $rva = [BitConverter]::ToUInt32($bytes, $directories + 8 * $table.Index)
        if ($rva -eq 0) { continue }
        $at = Get-Offset $rva
        while ($true) {
            $nameRva = [BitConverter]::ToUInt32($bytes, $at + $table.Name)
            if ($nameRva -eq 0) { break }
            $names.Add((Get-Name $nameRva))
            $at += $table.Size
        }
    }
    $names | Sort-Object -Unique
}

$failures = @(foreach ($item in $Path) {
        $file = (Resolve-Path -LiteralPath $item).Path
        $imports = @(Read-Imports $file)
        Write-Host "$(Split-Path -Leaf $file) imports: $($imports -join ', ')"
        $runtime = @($imports | Where-Object { $_ -match $forbidden })
        if ($runtime.Count) { "$(Split-Path -Leaf $file) needs the Visual C++ runtime: $($runtime -join ', ')" }
    })
if ($failures.Count) { throw ($failures -join "`n") }
Write-Output 'No program needs the Visual C++ runtime.'
