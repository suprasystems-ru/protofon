param(
    [string]$Out = 'D:\AI\PROTOFON\assets\uat\glossary_phrase.wav',
    [string]$Text = 'Поставили B3x два четыре и прото фон, гига эм, один эс.'
)
Add-Type -AssemblyName System.Speech
$dir = Split-Path -Parent $Out
New-Item -ItemType Directory -Force -Path $dir | Out-Null
$s = New-Object System.Speech.Synthesis.SpeechSynthesizer
$s.SelectVoice('Microsoft Irina Desktop')
$fmt = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$s.SetOutputToWaveFile($Out, $fmt)
$s.Speak($Text)
$s.Dispose()
Write-Output $Out
