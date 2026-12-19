# Assembles the zip from the exe that package.bat built. Only Git-tracked documents are copied.
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$version = [regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
$name = "dynamics-lab-$version-windows-x64"
$stage = Join-Path $PSScriptRoot "dist\$name"
$zip = "$stage.zip"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
if (Test-Path $zip) { Remove-Item $zip -Force }
New-Item -ItemType Directory $stage | Out-Null
Copy-Item dist\build\release\dynamics-lab.exe $stage
Copy-Item assets\START-HERE.txt $stage
Copy-Item LICENSE, LICENSE-MIT, LICENSE-APACHE, THIRD_PARTY_NOTICES.md, CREDITS.md, AI_DISCLOSURE.md $stage
Copy-Item LICENSES $stage -Recurse
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
try {
    Get-ChildItem $stage -Recurse -File | ForEach-Object {
        # Forward slashes, as the zip format requires (Compress-Archive in PowerShell 5 writes backslashes).
        $entry = "$name/" + $_.FullName.Substring($stage.Length + 1).Replace('\', '/')
        [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $_.FullName, $entry, 'Optimal')
    }
} finally { $archive.Dispose() }
$hash = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLower()
[IO.File]::WriteAllText("$zip.sha256", "$hash  $name.zip`n")
# Start this version's release notes from the template, keeping any draft already written.
$notes = Join-Path $PSScriptRoot "dist\release-notes-$version.md"
if (-not (Test-Path $notes)) {
    $template = [IO.File]::ReadAllText((Join-Path $PSScriptRoot 'docs\release-notes-template.md'))
    [IO.File]::WriteAllText($notes, $template.Replace('{{VERSION}}', $version))
}
Write-Host "$zip`nSHA-256 $hash`nRelease notes draft: $notes"
