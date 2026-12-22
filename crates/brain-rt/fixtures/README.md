# fixtures

## golden_search.json

Регрессионный golden-set поиска (см. `src/golden.rs` и `examples/search-quality-bench.rs`):
записи «путь → однострочное описание» и запросы с известным ответом.
Сгенерирован скриптом `gen_golden_search.py` из публичных источников:
каталог `library/` репозитория `rust-lang/rust` (sparse clone),
коммит `834b3b6309a8a61dc9194ced77a4112323daef46`; лицензия исходников —
MIT OR Apache-2.0. Описания взяты из первых строк `//!`-документации самих
файлов (для файлов без документации — из имени файла); запросы построены из
самых редких слов описания, поэтому ответ запроса — файл, чьё описание его
словарь покрывает. 60 записей, 60 запросов: 42 словарные (kind «registry»),
10 инженерных потребностей (kind «code»), 8 на платформенно-языковом стыке
библиотеки — C/FFI, Windows/Unix API, детекция CPU (kind «mlang»).

Пересборка: положить sparse-клон rust-lang/rust с checkout `library/` в
`/tmp/rust-lib-src/repo/library` (или передать путь первым аргументом) и
запустить `python3 fixtures/gen_golden_search.py [clone] [out.json]`.
Скрипт детерминирован: тот же клон даёт тот же JSON. Клон только читается —
в репозиторий попадает лишь сгенерированный JSON.

## diffbench/corpus.json

Бенч-корпус fastapply для `examples/edit-bench.rs` — те же источники, тот же
коммит и лицензия; пересобирается скриптом `diffbench/gen_corpus.py`
(воспроизводит закоммиченный файл побайтно). Подробности в
`diffbench/README.md`.
