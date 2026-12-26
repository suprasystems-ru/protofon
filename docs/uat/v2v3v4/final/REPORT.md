# PROTOFON — итоговый статус среза (2026-12-27)

## Репозиторий

- Ветка: `feature/v2-v4`
- GitHub: https://github.com/suprasystems-ru/protofon/tree/feature/v2-v4
- Тег v2.0.0: https://github.com/suprasystems-ru/protofon/releases/tag/v2.0.0
- Коммиты: `2068f10` (v2), `cc262a9` (имена слотов), `42341a0` (batch/SRT), `a1178cf` (прогресс), `6842183` (UAT attribution).

## Проверки

```text
cargo test
test result: ok. 29 passed; 0 failed; 3 ignored
```

- v2 perf: ~1.14 мс на 100-словном чанке (50 терминов, 500 итераций).
- v2 API/UI: 4 замены, sandbox score, Raw/Refined, rollback; `docs/uat/v2v3v4/v2/`.
- v3 имена слотов: глобальный и архивный sidecar, переписывание архива; `docs/uat/v2v3v4/v3/`.
- v3 diarization spike: DER 13.7% (rec_0055, 2 спикера), 16.9% (rec_0460, 4), 5.0% (rec_0012, 1) внешним sherpa-onnx CLI; в рантайм не встроено.
- v4 batch: wav → очередь → GigaAM → глоссарий → Raw/Refined + SRT + sidecar спикеров; UI-проверка `docs/uat/v2v3v4/v4/`.

## Локальный релиз

- `D:\AI\PROTOFON\protofon.exe`: SHA-256 `7A7C485A47F0738752F95DAED6165556BCEED7FF3027B3DC961CE2083034182F`
- `D:\AI\PROTOFON\dist\payload\protofon.exe`: тот же SHA-256.
- Ярлык: target `D:\AI\PROTOFON\protofon.exe`, working dir `D:\AI\PROTOFON`.
- `dist/setup.exe` не пересобран (остаётся старый bootstrap); это пункт релиза.

## Что не закрыто

1. Встроенный `trait SpeakerEngine` и `SourceSplit`/`AcousticHeuristic`/`OnnxEmbedding`; live-сегменты пока `SPEAKER_01` (имена слотов работают).
2. `OfflineRefinement`, merge/filter/статистика, `voices.bin`, калибровка порогов в рантайме.
3. Batch: потоковое медиа вместо полного WAV на диске, drag&drop, выбор дорожки, batch-диаризация, сохранение очереди.
4. RDP: ProcessLoopback, StereoSplitRdp, VirtualCableRouting, диагностика/анти-эхо.
5. Loopback на текущем стенде даёт 0; нужен render-endpoint/виртуальный кабель.
6. Финальный независимый UAT, установщик, теги v3/v4, merge в main.

## Вывод

v2 закрыт условно и подтверждён автотестами/API/UI/живым микрофоном. Явное требование пользователя — имена слотов спикеров в шапке записи и архива — реализовано и проверено. v4 получил рабочий минимальный файловый контур и SRT. Полные v3/v4 (акустическая диаризация в рантайме, RDP, потоковый batch) остаются незакрытыми; это зафиксировано в плане и отчётах, а не замаскировано.
