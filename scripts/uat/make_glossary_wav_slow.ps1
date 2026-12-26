param(
    [string]$Out = 'D:\AI\PROTOFON\assets\uat\glossary_phrase_slow.wav'
)
Add-Type -AssemblyName System.Speech
$s = New-Object System.Speech.Synthesis.SpeechSynthesizer
$s.SelectVoice('Microsoft Irina Desktop')
$s.Rate = -2
$fmt = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(16000, [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen, [System.Speech.AudioFormat.AudioChannel]::Mono)
$s.SetOutputToWaveFile($Out, $fmt)
$s.Speak('Поставили. Битрикс двадцать четыре. Протофон. Гига эм. Один эс.')
$s.Dispose()
Write-Output $Out
