# UAT v3.0 — спикеры (срез)

Дата: 2026-12-27. Стенд: Windows, `D:\AI\PROTOFON`.

> Обновление 2026-12-27: акустическая диаризация sherpa-onnx встроена в live/batch; см. раздел 13 в `FULL_TECH_DOC.md` и `final/REPORT.md`. Описанный ниже spike остаётся историей калибровки DER.

## 1. Что реализовано и проверено

### 1.1. Ручные имена слотов (запрос пользователя)

- Панель «Спикеры» в шапке страницы транскрибации: 8 слотов по умолчанию, кнопка «＋ слот»; имена можно задать до/во время записи.
- Панель «Спикеры архива» в детальной странице: имена хранятся в `<archive>.speakers.json`, не затрагивают другие архивы.
- API: `speakers_list {archive?}`, `speakers_rename {id,name,archive?}`, `speakers_add_slot {archive?}`.
- `Segment.speaker_id` стабилен; `Segment.speaker` — отображаемое имя. Переименование обновляет все реплики с этим id; `full_transcript`, экспорт и LLM получают имена.
- Архивный текст переписывается: `[00:00] Спикер 1: …` → `[00:00] Иван: …` (raw/refined/protocol).
- Скриншоты: [ui_speaker_slots_record.png](ui_speaker_slots_record.png), [ui_speaker_slots_archive.png](ui_speaker_slots_archive.png), [ui_speaker_slots_archive_renamed2.png](ui_speaker_slots_archive_renamed2.png).
- Автотесты: `cargo test` → 29 passed, 3 ignored; `speakers::tests::*`, `engine::tests::v3_speaker_names_apply_to_existing_segments`.

### 1.2. Акустическая диаризация: spike на sherpa-onnx

Модели (внешние, не входят в дистрибутив):

- `wespeaker_en_voxceleb_CAM++_LM.onnx` — 29 281 678 байт, SHA-256 `0BE5DAA2973CCF935FF75016AC908E78A2B8BBA6B0D92A4D51474A6F4E767704`;
- `pyannote-segmentation-3.0/model.onnx` — 5 992 913 байт (из `sherpa-onnx-pyannote-segmentation-3-0.tar.bz2`).

CLI: `sherpa-onnx-offline-speaker-diarization.exe --clustering.num-clusters=N --segmentation.pyannote-model=... --embedding.model=...`.

Результаты `score_rttm.py`:

| Файл | Спикеров ref/hyp | DER | Miss | FA | Confusion | Segment accuracy |
|---|---|---|---|---|---|---|
| `rec_0055` | 2/2 | **13.7%** | 0.4% | 3.0% | 10.3% | 74.0% |
| `rec_0460` | 4/4 | **16.9%** | 2.1% | 1.6% | 13.2% | 81.7% |
| `rec_0012` | 1/1 | **5.0%** | 1.5% | 3.5% | 0.0% | 100% |

Отчёты: [der_0055.md](der_0055.md), [der_rec_0460.md](der_rec_0460.md), [der_rec_0012.md](der_rec_0012.md); JSON: `der_0055.json`.

## 2. Ограничения среза

- Диаризация выполнена **внешним CLI-спайком** (batch, 60-секундные файлы), а не встроенным `trait SpeakerEngine` рантайма. В live-приложении все сегменты пока получают `SPEAKER_01`, имена слотов задаются вручную.
- `SourceSplit` (раздельные Mic/Loopback sink), `AcousticHeuristic`, `OnnxEmbedding`, `OfflineRefinement`, merge/filter/статистика и `voices.bin` ещё не встроены.
- Loopback на стенде даёт нулевой поток; для SourceSplit нужен выбор render endpoint.
- Для ASCII-пути к моделям использован junction `D:\AI\models` → `D:\AI\Локальные модели`; сам sherpa CLI не принимает кириллический путь в текущей консольной кодировке.

## 3. Вывод

Ручные имена слотов (явное требование пользователя) реализованы и проверены в UI/API/архивах. Акустическая диаризация подтверждена как рабочий внешний batch-спайк с приемлемым DER (13.7%/16.9%/5.0%) и правильным числом спикеров; интеграция в рантайм — следующий этап v3.
