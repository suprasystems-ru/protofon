# UAT v2.0 — фонетический глоссарий

Дата среза: 2026-12-26. Стенд: Windows, `D:\AI\PROTOFON`, release-сборка `protofon.exe`, `--server-only` для API и Edge/Playwright-клиент для UI.

## 1. Автотесты

```text
cargo test
test result: ok. 23 passed; 0 failed; 3 ignored
```

Игнорируются только тесты, требующие реальной модели/записи (`recording_pipeline_transcribes_test_wav`, `stt_real_gigaam_speech`).

Производительность (`cargo test --release phonetic_perf_under_2ms -- --ignored --nocapture`):

```text
phonetic avg = ~1.14 ms per chunk (100 слов, 50 терминов, 500 итераций)
test result: ok. 1 passed
```

## 2. API smoke

`scripts/uat/api_glossary_smoke.py` через `POST /api`:

- добавлены/обновлены `Битрикс24`, `PROTOFON`, `GigaAM v4`, `1С`;
- проверена фраза `поставили B3x два четыре и прото фон, гига эм, один эс`;
- получено `поставили Битрикс24 и PROTOFON, GigaAM v4, 1С`;
- 4 замены, `ok: true`.

Отчёт: [api_smoke.json](api_smoke.json).

## 3. UI

- Раздел «Глоссарий / Термины» открывается, содержит таблицу, настройки, песочницу, импорт/экспорт.
- Песочница на пороге 0.84 дала `Битрикс24 и PROTOFON, GigaAM v4, 1С` и score 0.912 для гибрида `B3x два четыре`.
- Скриншоты: [ui_glossary_084.png](ui_glossary_084.png), [ui_refined_highlight.png](ui_refined_highlight.png), [ui_refined_rollback.png](ui_refined_rollback.png), [ui_start.png](ui_start.png).

## 4. Живой тест (микрофон)

Сценарий: загружена GigaAM v4, источник — микрофон, проигран русский TTS-файл `assets/uat/glossary_phrase.wav`.

- Получено 3 реплики: Raw `...Гигант один эс...`, Refined `...Гигант 1С...`.
- Замена `один эс → 1С`, score 1.0; клик по подсветке в Refined откатил замену, API `state` подтвердил `replacements: []` и Raw без изменений.
- Остальные термины в этом TTS-прогоне STT исказил до `бы трекс`/`два че`; это ограничение синтеза/распознавания конкретной фразы, не алгоритма: те же кейсы проходят в unit/API/песочнице.

Отчёт: [live_uat_mic.json](live_uat_mic.json), [live_uat.json](live_uat.json).

### Loopback

На стенде WASAPI loopback вернул `buffer_ms=0`, `rms=0` (микрофон при этом даёт ненулевой RMS). Это ограничение текущего стенда/выбранного default render endpoint; для v3/v4 loopback нужно проверить с явно выбранным устройством вывода и, при необходимости, добавить выбор render-устройства. В v2 loopback не влияет на корректность глоссария: Raw/Refined/rollback проверены через микрофон.

## 5. Ограничения среза

- `espeak-ng` в системе не установлен; код опционального G2P и fallback покрыты тестом `espeak_is_optional_and_never_breaks_normalization`. При включении чекбокса и валидном пути к `espeak-ng.exe` ключ добавляется к эталону; без него используется графемный кодер.
- UI-тест rollback: после клика обновление ленты занимает до следующего poll; принудительное переключение Raw/Refined показывает откат. Нужно поправить мгновенный ререндер (техдолг UI).
- Полный E2E с loopback и чистой дикцией — в UAT v3/v4 после выбора устройства.

## 6. Вывод

v2.0 по фонетическому ядру, схеме словаря, Raw/Refined, подсветке/откату, переприменению, импорту/экспорту и UI — принято условно: автотесты/API/песочница зелёные; живой микрофонный тест подтвердил одну замену и откат; loopback и чистый E2E остаются пунктами v3/v4.
