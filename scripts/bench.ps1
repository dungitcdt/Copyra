<#
Times Copyra against robocopy and Explorer's own copy engine.

  scripts\bench.ps1 -From C: -To E: -Kind small

Works in a folder named copyra-bench on each drive and removes it afterwards.
Before every run the source is dropped from the Windows cache, so each tool
reads from the disk. Times end when the tool returns, as a person would see it;
Windows may still be writing cached data to the disk at that point.
#>
param(
    [string]$From = 'C:',
    [string]$To = 'C:',
    [ValidateSet('small', 'big')][string]$Kind = 'small',
    [int]$Rounds = 3,
    [int]$Files = 0,
    [int]$BigMB = 1024,
    [string[]]$Exe = @("$PSScriptRoot\..\target\release\copyra.exe"),
    [int[]]$Threads = @(0),
    [switch]$OnlyCopyra
)
$ErrorActionPreference = 'Stop'
if (-not $Files) { $Files = if ($Kind -eq 'small') { 4000 } else { 1 } }
Add-Type @'
using System; using System.IO; using System.Runtime.InteropServices;
public static class Bench {
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct Op { public IntPtr hwnd; public uint func; public string from, to; public ushort flags;
                public bool aborted; public IntPtr map; public string title; }
    [DllImport("shell32.dll", CharSet = CharSet.Unicode)] static extern int SHFileOperationW(ref Op op);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)]
    static extern IntPtr CreateFileW(string n, uint a, uint s, IntPtr p, uint c, uint f, IntPtr t);
    [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr h);
    public static int Explorer(string from, string to) {
        // Copy, silently, creating folders without asking.
        var op = new Op { func = 2, from = from + "\0", to = to + "\0", flags = 0x614 };
        return SHFileOperationW(ref op);
    }
    public static void Generate(string dir, int files, long bytes) {
        var random = new Random(1); var block = new byte[1 << 20]; random.NextBytes(block);
        for (int i = 0; i < files; i++) {
            var d = Path.Combine(dir, "d" + i / 100); if (i % 100 == 0) Directory.CreateDirectory(d);
            long left = bytes > 0 ? bytes : random.Next(500, 20000);
            using (var f = File.Create(Path.Combine(d, "f" + i + ".bin")))
            {
                for (; left > 0; left -= block.Length) f.Write(block, 0, (int)Math.Min(left, block.Length));
                // Otherwise writing this data would slow down the first run.
                if (bytes > 0) f.Flush(true);
            }
        }
    }
    // Opening a file unbuffered makes Windows drop its cached pages.
    public static void Uncache(string dir) {
        foreach (var f in Directory.EnumerateFiles(dir, "*", SearchOption.AllDirectories))
            CloseHandle(CreateFileW(f, 0x80000000, 7, IntPtr.Zero, 3, 0x20000000, IntPtr.Zero));
    }
}
'@
$source = "$From\copyra-bench\source"
$out = "$To\copyra-bench\out"
foreach ($d in "$From\copyra-bench", "$To\copyra-bench") {
    if (Test-Path $d) { throw "$d already exists; remove it first." }
}
try {
    if ($Kind -eq 'small') { [Bench]::Generate($source, $Files, 0) }
    else { [Bench]::Generate($source, $Files, $BigMB * 1MB) }

    $tools = [ordered]@{}
    foreach ($e in $Exe) {
        foreach ($t in $Threads) {
            $name = [IO.Path]::GetFileNameWithoutExtension($e) + $(if ($t) { " -t$t" })
            $extra = if ($t) { @('-t', $t) } else { @() }
            $tools[$name] = { & $e $source $out @extra | Out-Null }.GetNewClosure()
        }
    }
    if (-not $OnlyCopyra) {
        $tools['robocopy /MT:16'] = { robocopy $source "$out\source" /E /MT:16 /NFL /NDL /NP /NJH /NJS | Out-Null }
        $tools['robocopy'] = { robocopy $source "$out\source" /E /NFL /NDL /NP /NJH /NJS | Out-Null }
        $tools['Explorer'] = { [void][Bench]::Explorer($source, $out) }
    }
    $times = @{}
    $names = @($tools.Keys)
    for ($r = 0; $r -lt $Rounds; $r++) {
        # Each round starts with another tool, so none always runs first.
        for ($i = 0; $i -lt $names.Count; $i++) {
            $name = $names[($i + $r) % $names.Count]
            New-Item -ItemType Directory -Force $out | Out-Null
            [Bench]::Uncache($source)
            $watch = [Diagnostics.Stopwatch]::StartNew()
            & $tools[$name]
            $times[$name] += @($watch.Elapsed.TotalSeconds)
            $got = @(Get-ChildItem $out -Recurse -File).Count
            if ($got -ne $Files) { Write-Warning "$name copied $got of $Files files" }
            Remove-Item -Recurse -Force $out
        }
    }
    foreach ($name in $names) {
        $t = @($times[$name] | Sort-Object)
        '{0} -> {1} {2,-5} {3,-18} median {4,6:n2}s   ({5})' -f $From, $To, $Kind, $name,
            (($t[[math]::Floor(($t.Count - 1) / 2)] + $t[[math]::Floor($t.Count / 2)]) / 2), (($times[$name] | ForEach-Object { '{0:n2}' -f $_ }) -join ' ')
    }
}
finally {
    foreach ($d in "$From\copyra-bench", "$To\copyra-bench") {
        if (Test-Path $d) { Remove-Item -Recurse -Force $d }
    }
}
