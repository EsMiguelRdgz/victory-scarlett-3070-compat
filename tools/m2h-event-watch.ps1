# Process-local read-only subscription, active from before physical preflight through worker exit.
$ErrorActionPreference='Stop'
$parent=Get-Process -Id ([int]$env:M2H_WORKER_PID)
$query="*[System[(Provider[@Name='Microsoft-Windows-Kernel-Power'] and EventID=41) or Provider[@Name='Microsoft-Windows-WHEA-Logger'] or (Provider[@Name='Display'] and EventID=4101)]]"
$filter=[Diagnostics.Eventing.Reader.EventLogQuery]::new('System',[Diagnostics.Eventing.Reader.PathType]::LogName,$query)
$watcher=[Diagnostics.Eventing.Reader.EventLogWatcher]::new($filter)
try {
    Register-ObjectEvent -InputObject $watcher -EventName EventRecordWritten -SourceIdentifier M2HHealth | Out-Null
    $watcher.Enabled=$true
    [Console]::WriteLine('M2H_HEALTH_READY')
    while (!$parent.HasExited) {
        $event=Wait-Event -SourceIdentifier M2HHealth -Timeout 1
        if ($event) {
            $record=$event.SourceEventArgs.EventRecord
            if (!$record) {throw 'System event subscription failed'}
            [Console]::WriteLine("M2H_STABILITY_STOP provider=$($record.ProviderName) event=$($record.Id) record=$($record.RecordId)")
            exit 3
        }
    }
} finally {$watcher.Dispose()}
