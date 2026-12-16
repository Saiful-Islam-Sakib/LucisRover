param([string]$Action = 'dump', [string]$Target = '')
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$root = [Windows.Automation.AutomationElement]::RootElement
$w = $root.FindAll('Children', [Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.ClassName -eq 'TWizardForm' } | Select-Object -First 1
if (-not $w) { 'NO WIZARD WINDOW'; exit 2 }
$all = $w.FindAll('Descendants', [Windows.Automation.Condition]::TrueCondition)
function Info($e) {
    $t = ''
    $o = $null
    if ($e.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$o)) { $t = " toggle=$($o.Current.ToggleState)" }
    "{0} | '{1}' | {2}{3} | enabled={4} off={5}" -f $e.Current.ControlType.ProgrammaticName.Replace('ControlType.', ''), $e.Current.Name, $e.Current.ClassName, $t, $e.Current.IsEnabled, $e.Current.IsOffscreen
}
switch ($Action) {
    'dump' { foreach ($e in $all) { if ($e.Current.Name -or $e.Current.ControlType.ProgrammaticName -match 'CheckBox|Button|Edit') { Info $e } } }
    'click' {
        $e = $all | Where-Object { $_.Current.Name -like "*$Target*" -and $_.Current.IsEnabled } | Select-Object -First 1
        if (-not $e) { "NOT FOUND: $Target"; exit 3 }
        $o = $null
        if ($e.TryGetCurrentPattern([Windows.Automation.InvokePattern]::Pattern, [ref]$o)) { $o.Invoke(); "invoked $($e.Current.Name)" }
        elseif ($e.TryGetCurrentPattern([Windows.Automation.TogglePattern]::Pattern, [ref]$o)) { $o.Toggle(); "toggled $($e.Current.Name) -> $($o.Current.ToggleState)" }
        elseif ($e.TryGetCurrentPattern([Windows.Automation.SelectionItemPattern]::Pattern, [ref]$o)) { $o.Select(); "selected $($e.Current.Name)" }
        else { "no pattern for $($e.Current.Name)" }
    }
}
