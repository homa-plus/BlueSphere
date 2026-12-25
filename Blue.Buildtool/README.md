# Blue.Buildtool — документация по коду

В каталоге находятся три независимых Go-модуля. Каждый пакет решает отдельную задачу и может использоваться отдельно. Документация по запуску утилит из `tools/` вынесена в [README_TOOLS.md](README_TOOLS.md).

## Структура модулей

- `diff/` — модуль `diffapply`, пакет `applydiff`;
- `pack/` — модуль `packq`, пакет `packq`;
- `slfdata/` — модуль `selfdata`, пакет `selfdata`;
- `buildtool/` — CLI-оркестратор сборки и его внутренняя реализация;
- `tools/` — вспомогательные CLI-утилиты.

## Подключение модулей

У модулей собственные `go.mod`. При разработке внутри одного репозитория их удобно подключать через `replace` в `go.mod` своего проекта:

```go
require (
    diffapply v0.0.0
    packq v0.0.0
    selfdata v0.0.0
)

replace diffapply => ./path/to/Blue.Buildtool/diff
replace packq => ./path/to/Blue.Buildtool/pack
replace selfdata => ./path/to/Blue.Buildtool/slfdata
```

Пути справа должны указывать на реальные каталоги модулей. Имена модулей слева соответствуют директивам `module` в их `go.mod`.

## diff — применение патча

Пакет `applydiff` применяет unified diff или git diff к содержимому одного файла в памяти. Файловая система не затрагивается.

```go
import "diffapply"

func patchFile(source, patch []byte) ([]byte, error) {
    result, err := applydiff.Apply(source, patch)
    if err != nil {
        return nil, err
    }
    return result, nil
}
```

- `src` — исходное содержимое файла.
- `patch` — патч в формате unified diff или git diff.
- Результат возвращается новым `[]byte`; исходный массив не изменяется.
- Поддерживается изменение, создание (пустой `src`) и удаление файла.
- Патч должен описывать изменения ровно одного файла. Несколько файлов или некорректный diff приводят к ошибке.
- Дополнительные `gitdiff.ApplyOption` можно передать после `patch`.
- Если координаты hunks устарели, пакет пытается найти полный старый фрагмент в исходнике и перемещает его только при единственном точном совпадении. Относительный порядок и отсутствие пересечений обязательны.
- Если фрагмент неоднозначен, его старые строки отсутствуют или hunk не содержит строк для привязки (например, чистая вставка), автоматическое перемещение отменяется и возвращается ошибка конфликта `*gitdiff.Conflict`. Нечёткое и семантическое слияние не выполняется.

## packq — формат и API архива

Пакет `packq` сохраняет набор файлов и метаданные в один архив. Метаданные сериализуются в protobuf и сжимаются Zstandard; содержимое каждого файла сжимается отдельно.

### Создание архива

```go
import "packq"

func createArchive() error {
    text := []byte("Hello, PackQ!")
    image := []byte{0x01, 0x02, 0x03}

    files := []packq.WFileEntry{
        {Name: "readme.txt", Data: &text},
        {Name: "assets/image.bin", Data: &image},
        {Name: "empty.dat", Data: nil},
    }

    meta := packq.MetaData{
        Name:     "example",
        Owner:    "BlueSphere",
        Priority: 10,
        Tags:     map[string]string{"kind": "demo"},
    }

    return packq.WritePQ("example.pq", meta, files)
}
```

`Data` — указатель на байтовый срез; `nil` означает пустой файл. `WritePQ` сам строит Zstandard-словарь по содержимому, если для этого достаточно образцов. Переданный в `MetaData.CompressionDict` словарь игнорируется.

### Чтение архива

```go
func readArchive(path string) error {
    archive, err := packq.ReadPQ(path)
    if err != nil {
        return err
    }

    fmt.Println(archive.Meta.Name, archive.Meta.Owner)

    for _, file := range archive.Files {
        data, err := file.Read()
        if err != nil {
            return err
        }
        fmt.Println(file.Name, len(data))
    }
    return nil
}
```

`ReadPQ` читает заголовок и protobuf-метаданные, но не загружает содержимое всех файлов. Каждый `FileEntry.Read()` отдельно читает нужный диапазон архива, проверяет CRC32 сжатых данных, распаковывает его и проверяет исходный размер. Поэтому записи следует читать через `FileEntry`, полученные из `ReadPQ`: отдельно созданная запись не привязана к архиву и вернёт `ErrNotBound`.

### Структура формата

Архив состоит из трёх частей:

1. Заголовок размером 12 байт (big-endian): контрольная сигнатура, размер сжатых метаданных, размер исходных метаданных и CRC32 сжатых метаданных.
2. Метаданные PackQ: protobuf, сжатый Zstandard.
3. Блок файловых данных: отдельные Zstandard-потоки подряд. Смещения в `FileEntry.Offset` отсчитываются от начала этого блока.

Основные ошибки формата: `ErrBadMagic`, `ErrChecksum`, `ErrCorrupt`, `ErrNotBound`, `ErrTooLarge`.

## selfdata — данные в конце файла

Пакет `selfdata` позволяет дописать сжатый блок данных в конец любого файла, а затем прочитать его. Это можно использовать, например, чтобы хранить дополнительные данные внутри EXE.

### Добавление данных

```go
import "selfdata"

func attachData(path string, payload []byte) error {
    return selfdata.AppendData(path, payload)
}
```

`AppendData` дописывает в конец указанного файла Zstandard-сжатые данные и 12-байтовый footer:

- размер исходных данных — uint32, little-endian;
- размер сжатых данных — uint32, little-endian;
- CRC32 сжатого блока — uint32, little-endian.

Размер исходного и сжатого блока не должен превышать диапазон uint32. Обычно этот метод вызывается упаковщиком после сборки EXE, когда целевой файл уже закрыт.

### Чтение данных из файла

```go
func loadData(path string) ([]byte, error) {
    data, err := selfdata.ReadData(path)
    if err != nil {
        return nil, err
    }
    // nil, nil означает, что дополнительного блока нет.
    return data, nil
}
```

`ReadData(path)` читает footer и блок из указанного файла. Метод открывает файл самостоятельно, проверяет CRC32 и распаковывает данные.

### Чтение из текущего EXE

```go
func loadEmbeddedData() ([]byte, error) {
    data, err := selfdata.ReadSelfData()
    if err != nil {
        return nil, err
    }
    return data, nil
}
```

`ReadSelfData()` определяет путь текущего исполняемого файла через `os.Executable()` и делегирует чтение в `ReadData(path)`. Оба метода возвращают `nil, nil`, если файл короче footer (дополнительного блока нет). Повреждённый блок может вернуть `ErrInvalidData` или `ErrChecksum`.

## buildtool — оркестратор сборки

Каталог `buildtool/` содержит команду, которая собирает проект из `.pq`-пакетов по конфигурации. Она использует модули `packq`, `selfdata` и `diffapply`. Основная логика вынесена в `buildtool/internal/bt`.

### Загрузка конфигурации

Конфигурация берётся из файла, вшитого в исполняемый файл через `selfdata`. Если встроенной конфигурации нет, Buildtool сначала ищет `config.json` рядом с собственным исполняемым файлом, затем — в текущем каталоге (fallback для разработки). Флаг `-config` задаёт файл явно. Все относительные пути конфигурации разрешаются относительно каталога файла конфигурации; при встроенной конфигурации — относительно каталога Buildtool.

Формат конфигурации — мягкий JSON: допускаются комментарии `//` и `/* */`, пояснения в круглых скобках, ключи без кавычек, а запятые между строками и лишние запятые перед `}` или `]` можно опускать.

Пример (сокращённый вариант структуры из корневого `config.json`):

```json
{
  "core": "server-%version%.pq",
  "plugins": "plugins",
  "build": "build",
  "dist": "dist",
  "logbuild": "dist/build.log",
  "command": {
    "common": {
      "check_env": { "command": "rustc --version", "result": "rustc 1.97" },
      "setup_env": { "command": "rustup toolchain install 1.97 --profile minimal" },
      "build": { "command": "cargo build --release", "result": "target/release/server.exe" },
      "run": { "command": "server.exe" }
    },
    "linux": {
      "check_env": { "command": "rustc --version", "result": "rustc 1.97" },
      "setup_env": { "command": "rustup toolchain install 1.97 --profile minimal" },
      "build": { "command": "cargo build --release", "result": "target/release/server" },
      "run": { "command": "./server" }
    }
  }
}
```

Профиль выбирается флагом `-profile`. Значение `result` зависит от шага:

- `check_env` — подстрока, которая должна быть в выводе команды. Если `result` пуст, достаточно кода возврата 0.
- `build` — путь к результату относительно каталога `build`. Результат копируется в `dist`, и в копию вшивается distinfo.
- `setup_env` и `run` — `result` не используется.

Команды получают переменные окружения `BT_BUILD`, `BT_DIST`, `BT_PROFILE`; команда `run` дополнительно получает `BT_ARTIFACT`.

### Формат пакета .pq

Пакет содержит `manifest.json`, `source/`, `diff/` и `tools/`.

Пример манифеста:

```json
{
  "id": "example-plugin",
  "name": "Example Plugin",
  "version": "1.2.0",
  "priority": 100,
  "dependencies": [
    { "id": "network-plugin", "version": "^2.0.0" }
  ],
  "tools": [
    {
      "name": "prepare",
      "path": "tools/prepare.py",
      "phase": "prepare",
      "apply": "self",
      "args": ["--file", "{file_name}"]
    }
  ]
}
```

- **Порядок применения.** Сначала идут пакеты, от которых зависят другие. Среди готовых раньше идёт пакет с меньшим `priority`, затем с меньшей версией, затем по `id`. Отсутствующая зависимость, неподходящая версия и цикл дают ошибку.
- **Фазы инструментов.** `prepare` запускается до применения diff. `generate` запускается после diff. Другие значения дают ошибку манифеста.
- **Применение инструментов.** Поле `apply` принимает `self`, `core`, `plugins` или `all`.
- **Подстановки аргументов.** В `args` доступны `{file_name}`, `{package}`, `{source_dir}`, `{build_dir}` и `{owner}`. Если есть `{file_name}`, инструмент запускается для каждого файла из `source/` целевых пакетов. Рабочий каталог — корень пакета-владельца.
- **Diff.** Файл `diff/<путь>.diff` (или `.patch`) патчит `source/<путь>` того же пакета. Если исходника нет, патч получает пустой вход, так создаются новые файлы.

### Этапы сборки

1. Читается конфигурация и выбирается профиль.
2. Выполняется `check_env`. При неудаче выполняется `setup_env` и проверка повторяется.
3. Находится core по шаблону `%version%`, собираются плагины, читаются манифесты и строится порядок применения.
4. Строится distinfo: он содержит манифесты, порядок, build-команду и список файлов с размерами и CRC32. Распаковывается только `manifest.json`, остальные файлы не читаются. Структура сериализуется в Protocol Buffers по схеме `buildtool/internal/bt/distinfo.proto`, затем сжимается Zstandard и сохраняется в `dist/distinfo`. В артефакт вшивается тот же сжатый блок, поэтому сравнение отпечатка остаётся побайтовым и детерминированным.
5. Distinfo сравнивается с вшитым в `dist/<результат>`. При совпадении сборка пропускается.
6. Иначе файлы пакетов пишутся в `build/<id>/` (параллельно), запускаются `prepare`-инструменты, применяются diff, запускаются `generate`-инструменты, выполняется `build`, результат копируется в `dist` и в него вшивается distinfo.
7. При запуске через `Blue.Restartutl` Buildtool записывает команду `run` из выбранного профиля во временный handoff-файл. Сам Buildtool сервер не запускает: это делает Restartutl из каталога `dist`, с переменными окружения `BT_BUILD`, `BT_DIST`, `BT_PROFILE` и `BT_ARTIFACT`. При совпадении distinfo сборка пропускается, но команда запуска всё равно передаётся supervisor-процессу.

Файлы прошлого запуска, которых больше нет в пакетах, удаляются. Список хранится в `build/.buildtool-state.json`. Остальное содержимое `build` (например, результаты build-команды) не трогается. Лог `logbuild` перезаписывается при каждом запуске.

Флаги CLI:

- `-config <файл>` — путь к конфигурации;
- `-profile <имя>` — профиль команд;
- `-force` — пересобрать всегда;
- `-no-run` — только собрать, не передавать команду запуска Restartutl.

## Проверка и тестирование

Тесты модулей запускаются из каталогов соответствующих модулей:

```sh
cd diff && go test ./...
cd pack && go test ./...
cd slfdata && go test ./...
cd buildtool && go test ./internal/bt/
```


## Blue.Restartutl — запуск и перезапуск сервера

`Blue.Restartutl` должен находиться рядом с `buildtool` (или `buildtool.exe`). Он запускает Buildtool с `-blu 0`, передаёт ему все пользовательские аргументы, кроме отдельного `-`, а затем выполняет полученную из профиля `run.command`.

Флаг `-restart` включает автоматический перезапуск сервера при ненулевом коде завершения. Старый флаг `-wake-up` оставлен как псевдоним. Ошибки Buildtool не приводят к перезапуску; штатное завершение сервера с кодом 0 завершает Restartutl. Между аварийными перезапусками выдерживается пауза 2 секунды. Флаги Buildtool, включая `-profile`, `-force`, `-no-run` и `-log-lvl`, передаются без изменений.
