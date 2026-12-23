[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Tag,

    [string]$ChangelogPath = "CHANGELOG.md",

    [string]$OutputPath = "",

    [string]$RepoUrl = "https://github.com/Defenex/MagicMic",

    [string]$Date = (Get-Date).ToUniversalTime().ToString("yyyy-MM-dd"),

    [switch]$UpdateChangelog
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

function Normalize-Newlines {
    param([string]$Text)
    if ($null -eq $Text) { return "" }
    return ($Text -replace "`r`n", "`n") -replace "`r", "`n"
}

function Write-Utf8NoBom {
    param(
        [string]$Path,
        [string]$Content
    )
    $fullPath = if ([System.IO.Path]::IsPathRooted($Path)) {
        $Path
    } else {
        Join-Path (Get-Location) $Path
    }
    $dir = Split-Path -Parent $fullPath
    if (-not [string]::IsNullOrWhiteSpace($dir) -and -not (Test-Path -LiteralPath $dir)) {
        New-Item -ItemType Directory -Force -Path $dir | Out-Null
    }
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($fullPath, $Content, $utf8NoBom)
}

function Get-ChangelogSections {
    param([string]$Content)

    $normalized = Normalize-Newlines $Content
    $pattern = '(?m)^##\s+\[([^\]]+)\][^\n]*$'
    $matches = [regex]::Matches($normalized, $pattern)

    $preamble = if ($matches.Count -gt 0) {
        $normalized.Substring(0, $matches[0].Index).TrimEnd()
    } else {
        $normalized.TrimEnd()
    }

    $sections = New-Object System.Collections.Generic.List[object]
    for ($i = 0; $i -lt $matches.Count; $i++) {
        $m = $matches[$i]
        $headerLine = $m.Value.TrimEnd()
        $label = $m.Groups[1].Value.Trim()
        $bodyStart = $m.Index + $m.Length
        $bodyEnd = if ($i + 1 -lt $matches.Count) {
            $matches[$i + 1].Index
        } else {
            $normalized.Length
        }
        $body = $normalized.Substring($bodyStart, $bodyEnd - $bodyStart).Trim()
        $sections.Add([PSCustomObject]@{
            Label      = $label
            HeaderLine = $headerLine
            Body       = $body
        })
    }

    return [PSCustomObject]@{
        Preamble = $preamble
        Sections = $sections
    }
}

function Find-Section {
    param(
        [object]$Parsed,
        [string[]]$Labels
    )
    foreach ($sec in $Parsed.Sections) {
        foreach ($lbl in $Labels) {
            if ($sec.Label.Equals($lbl, [System.StringComparison]::OrdinalIgnoreCase)) {
                return $sec
            }
        }
    }
    return $null
}

function Get-GitEndAndPrevRef {
    param([string]$TargetTag)

    $tagExists = $false
    $null = git rev-parse -q --verify "refs/tags/$TargetTag" 2>$null
    if ($LASTEXITCODE -eq 0) {
        $tagExists = $true
    }

    $endRef = if ($tagExists) { $TargetTag } else { "HEAD" }
    $describeFrom = if ($tagExists) { "$TargetTag^" } else { "HEAD" }

    $prevTag = ""
    $null = git rev-parse -q --verify $describeFrom 2>$null
    if ($LASTEXITCODE -eq 0) {
        $prevOut = git describe --tags --abbrev=0 --match "v*" $describeFrom 2>$null
        if ($LASTEXITCODE -eq 0 -and -not [string]::IsNullOrWhiteSpace($prevOut)) {
            $prevTag = ($prevOut | Select-Object -First 1).Trim()
        }
    }

    return [PSCustomObject]@{
        EndRef  = $endRef
        PrevTag = $prevTag
    }
}

function Build-NotesFromGitLog {
    param(
        [string]$PrevTag,
        [string]$EndRef
    )

    $range = if ([string]::IsNullOrWhiteSpace($PrevTag)) {
        $EndRef
    } else {
        "$PrevTag..$EndRef"
    }

    $rawLines = git log --no-merges --pretty=format:"%s" $range
    if ($LASTEXITCODE -ne 0) {
        throw "git log failed for range '$range'."
    }

    $groups = [ordered]@{
        "Added"                 = New-Object System.Collections.Generic.List[string]
        "Fixed"                 = New-Object System.Collections.Generic.List[string]
        "Performance"           = New-Object System.Collections.Generic.List[string]
        "Changed / Maintenance" = New-Object System.Collections.Generic.List[string]
        "Other"                 = New-Object System.Collections.Generic.List[string]
    }

    $ccRegex = [regex]'^(?<type>[a-zA-Z]+)(?:\((?<scope>[^)]+)\))?(?<breaking>!)?:\s*(?<desc>.+)$'
    foreach ($line in $rawLines) {
        if ([string]::IsNullOrWhiteSpace($line)) { continue }
        $subj = $line.Trim()

        if ($subj -match '\[skip ci\]') { continue }
        if ($subj -match '^chore(?:\([^)]*\))?:\s*bump workspace version\b') { continue }

        $m = $ccRegex.Match($subj)
        if ($m.Success) {
            $type = $m.Groups["type"].Value.ToLowerInvariant()
            $scope = $m.Groups["scope"].Value.Trim()
            $breaking = $m.Groups["breaking"].Value -eq "!"
            $desc = $m.Groups["desc"].Value.Trim()

            $bucket = switch ($type) {
                "feat"     { "Added" }
                "fix"      { "Fixed" }
                "perf"     { "Performance" }
                "refactor" { "Changed / Maintenance" }
                "docs"     { "Changed / Maintenance" }
                "test"     { "Changed / Maintenance" }
                "build"    { "Changed / Maintenance" }
                "ci"       { "Changed / Maintenance" }
                "chore"    { "Changed / Maintenance" }
                "style"    { "Changed / Maintenance" }
                default    { "Other" }
            }

            $prefix = if ($breaking) { "**Breaking:** " } else { "" }
            $entry = if (-not [string]::IsNullOrWhiteSpace($scope)) {
                "- $prefix**${scope}**: $desc"
            } else {
                "- $prefix$desc"
            }
            $groups[$bucket].Add($entry)
        } else {
            $groups["Other"].Add("- $subj")
        }
    }

    $parts = New-Object System.Collections.Generic.List[string]
    foreach ($key in $groups.Keys) {
        if ($groups[$key].Count -gt 0) {
            $parts.Add("### $key`n" + ($groups[$key] -join "`n"))
        }
    }

    if ($parts.Count -eq 0) {
        return "- No notable changes recorded."
    }
    return ($parts -join "`n`n")
}

$bareVersion = $Tag.TrimStart('v', 'V')
$versionLabels = @($Tag, $bareVersion) | Select-Object -Unique

$parsed = $null
if (Test-Path -LiteralPath $ChangelogPath) {
    $rawChangelog = [System.IO.File]::ReadAllText((Resolve-Path -LiteralPath $ChangelogPath))
    $parsed = Get-ChangelogSections $rawChangelog
}

$refs = Get-GitEndAndPrevRef -TargetTag $Tag
$existingVersionSec = if ($null -ne $parsed) { Find-Section -Parsed $parsed -Labels $versionLabels } else { $null }
$unreleasedSec = if ($null -ne $parsed) { Find-Section -Parsed $parsed -Labels @("Unreleased") } else { $null }

$source = ""
$notesBody = ""
if ($null -ne $existingVersionSec -and -not [string]::IsNullOrWhiteSpace($existingVersionSec.Body)) {
    $source = "changelog-version"
    $notesBody = $existingVersionSec.Body
} elseif ($null -ne $unreleasedSec -and -not [string]::IsNullOrWhiteSpace($unreleasedSec.Body)) {
    $source = "changelog-unreleased"
    $notesBody = $unreleasedSec.Body
} else {
    $source = "git-log"
    $notesBody = Build-NotesFromGitLog -PrevTag $refs.PrevTag -EndRef $refs.EndRef
}

Write-Host "Release notes source: $source (tag=$Tag, prev=$($refs.PrevTag), end=$($refs.EndRef))"

$releaseBody = $notesBody
if (-not [string]::IsNullOrWhiteSpace($refs.PrevTag)) {
    $compareUrl = "$($RepoUrl.TrimEnd('/'))/compare/$($refs.PrevTag)...$Tag"
    $releaseBody = "$notesBody`n`n**Full Changelog**: $compareUrl"
}

if (-not [string]::IsNullOrWhiteSpace($OutputPath)) {
    Write-Utf8NoBom -Path $OutputPath -Content ($releaseBody.TrimEnd() + "`n")
    Write-Host "Wrote release notes to $OutputPath"
} else {
    Write-Output $releaseBody
}

if ($UpdateChangelog) {
    if ($null -ne $existingVersionSec) {
        Write-Host "CHANGELOG.md already contains a section for $Tag; skipping update."
    } else {
        $preamble = if ($null -ne $parsed -and -not [string]::IsNullOrWhiteSpace($parsed.Preamble)) {
            $parsed.Preamble
        } else {
            "# Changelog`n`nAll notable changes to MagicMic are documented in this file."
        }

        $builder = New-Object System.Collections.Generic.List[string]
        $builder.Add($preamble)
        $builder.Add("## [Unreleased]")
        $builder.Add("## [$Tag] - $Date`n`n$notesBody")

        if ($null -ne $parsed) {
            foreach ($sec in $parsed.Sections) {
                if ($sec.Label.Equals("Unreleased", [System.StringComparison]::OrdinalIgnoreCase)) {
                    continue
                }
                if ([string]::IsNullOrWhiteSpace($sec.Body)) {
                    $builder.Add($sec.HeaderLine)
                } else {
                    $builder.Add("$($sec.HeaderLine)`n`n$($sec.Body)")
                }
            }
        }

        $updated = ($builder -join "`n`n").TrimEnd() + "`n"
        Write-Utf8NoBom -Path $ChangelogPath -Content $updated
        Write-Host "Updated $ChangelogPath with section [$Tag] - $Date"
    }
}
