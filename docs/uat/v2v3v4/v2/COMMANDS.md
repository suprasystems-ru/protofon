# Команды воспроизведения UAT v2

```powershell
# 1. Автотесты и release-сборка
cargo test
cargo build --release
Copy-Item target\release\protofon.exe .\protofon.exe -Force

# 2. API smoke (приложение уже запущено в --server-only)
python scripts\uat\api_glossary_smoke.py --url http://127.0.0.1:<port>/ --out docs\uat\v2v3v4\v2\api_smoke.json

# 3. Живой микрофонный тест (русский TTS)
powershell -ExecutionPolicy Bypass -File scripts\uat\make_glossary_wav.ps1
python scripts\uat\live_glossary_uat.py --url http://127.0.0.1:<port>/ --audio assets/uat/glossary_phrase.wav --source mic --out docs\uat\v2v3v4\v2\live_uat_mic.json

# 4. Скоринг диаризации (v3)
python scripts\uat\score_rttm.py --rttm assets\uat\ru_book_mix_rec_0055.rttm --segments hyp.json
```

Фикстуры скачиваются `python scripts/uat/fetch_fixtures.py`; аудио не входит в дистрибутив (CC-BY-4.0, см. `ATTRIBUTION.md`).
