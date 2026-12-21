# Blue.Buildtool: diff, packq и selfdata

В каталоге находятся три независимых Go-модуля. Каждый пакет решает отдельную задачу и может использоваться отдельно.

## Подключение

Модули имеют собственные `go.mod`:

- `diff/` — модуль `diffapply`, пакет `applydiff`;
- `pack/` — модуль `packq`, пакет `packq`;
- `slfdata/` — модуль `selfdata`, пакет `selfdata`.

При разработке внутри одного репозитория удобно подключать их через `replace` в `go.mod` своего проекта:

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
- Если контекст патча не совпадает с исходным файлом, возвращается ошибка конфликта `*gitdiff.Conflict`.

## packq — архив PackQ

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

---

## buildtool — оркестратор сборки

Каталог `buildtool/` — команда, которая собирает проект из `.pq`-пакетов по конфигурации. Она использует модули `packq`, `selfdata` и `diffapply`. Логика вынесена в `buildtool/internal/bt` без сторонних зависимостей.

### Конфигурация

Конфигурация берётся из файла, вшитого в исполняемый файл через selfdata (см. `tools/inject_config.go`). Если его нет, читается `config.json` из текущего каталога. Флаг `-config` задаёт файл явно.

Формат «мягкий» JSON: допускаются комментарии `//` и `/* */`, пояснения в круглых скобках, ключи без кавычек, а запятые между строками и лишние запятые перед `}` или `]` можно опускать.

```
{
	core: "server-%version%.pq"   // главный файл; версия берётся из имени файла
	plugins: "plugins"            // каталог с *.pq (поиск рекурсивный)
	build: "build"
	dist: "dist"
	logbuild: "dist/build.log"

	command: {
		common: {                 // профиль; выбирается флагом -profile
			check_env: { command: "go version", result: "go1.2" }
			setup_env: { command: "./install-deps.sh" }
			build:     { command: "go build -o server.exe .", result: "server.exe" }
			run:       { command: "./server.exe" }
		}
	}
}
```

Значение `result` зависит от шага:

- `check_env` — подстрока, которая должна быть в выводе команды. Если `result` пуст, достаточно кода возврата 0.
- `build` — путь к результату относительно каталога `build`. Результат копируется в `dist`, и в копию вшивается distinfo.
- `setup_env` и `run` — `result` не используется.

Команды получают переменные окружения `BT_BUILD`, `BT_DIST`, `BT_PROFILE`, а `run` дополнительно `BT_ARTIFACT`.

### Пакет `.pq`

Внутри архива лежат `manifest.json`, `source/`, `diff/` и `tools/`:

```
{
  id: "example-plugin", name: "Example Plugin", version: "1.2.0", priority: 100,
  dependencies: [ { id: "network-plugin", version: "^2.0.0" } ],
  tools: [
    { name: "prepare", path: "tools/prepare.py", phase: "prepare",
      apply: "self",                   // self | core | plugins | all
      args: ["--file", "{file_name}"] }
  ]
}
```

- **Порядок применения.** Сначала идут пакеты, от которых зависят другие. Среди готовых раньше идёт пакет с меньшим `priority`, затем с меньшей версией, затем по `id`. Отсутствующая зависимость, неподходящая версия и цикл дают ошибку.
- **Фазы инструментов.** `prepare` запускается на шаге 5.2, до применения diff. `generate` запускается на шаге 5.3, после diff. В примере спецификации стояли фазы `patch` и `compile`, но шаги описаны через `prepare` и `generate`, поэтому реализованы именно они. Другие значения дают ошибку манифеста.
- **Запуск инструментов.** `.py` запускается через python3, `.sh` через sh, `.go` через `go run`, `.rs` компилируется rustc, остальное исполняется напрямую. В `args` доступны подстановки `{file_name}`, `{package}`, `{source_dir}`, `{build_dir}` и `{owner}`. Если есть `{file_name}`, инструмент запускается для каждого файла из `source/` целевых пакетов. Рабочий каталог — корень пакета-владельца.
- **Diff.** Файл `diff/<путь>.diff` (или `.patch`) патчит `source/<путь>` того же пакета. Если исходника нет, патч получает пустой вход, так создаются новые файлы.

### Шаги сборки

1. Читается конфигурация и выбирается профиль.
2. Выполняется `check_env`. При неудаче выполняется `setup_env` и проверка повторяется.
3. Находится core по шаблону `%version%`, собираются плагины, читаются манифесты и строится порядок применения.
4. Строится distinfo: он содержит манифесты, порядок, build-команду и список файлов с размерами и CRC32. Распаковывается только `manifest.json`, остальные файлы не читаются. Distinfo сохраняется в `dist/distinfo`.
5. Distinfo сравнивается с вшитым в `dist/<результат>`. При совпадении сборка пропускается.
6. Иначе: файлы пакетов пишутся в `build/<id>/` (параллельно), запускаются `prepare`-инструменты, применяются diff, запускаются `generate`-инструменты, выполняется `build`, результат копируется в `dist` и в него вшивается distinfo.
7. Запускается `run` в каталоге `dist`.

Файлы прошлого запуска, которых больше нет в пакетах, удаляются. Список хранится в `build/.buildtool-state.json`. Остальное содержимое `build` (например, результаты build-команды) не трогается. Лог `logbuild` перезаписывается при каждом запуске.

Флаги: `-config <файл>`, `-profile <имя>`, `-force` (пересобрать всегда), `-no-run` (только собрать).

Сборка и тесты:

```sh
cd buildtool && go build -o buildtool .
cd buildtool && go test ./internal/bt/
```

---

## tools/packdir — создание .pq из директории

Команда `tools/packdir` рекурсивно собирает содержимое каталога и записывает его в архив PackQ. Для каждого обычного файла сохраняется путь относительно исходного каталога с разделителями `/`. Пустые файлы и скрытые файлы также включаются; пустые директории не записываются, поскольку формат PackQ хранит файлы, а не отдельные записи каталогов. Символьные ссылки и специальные файлы приводят к ошибке.

Запуск из каталога `Blue.Buildtool/tools`:

```sh
go run ./packdir -src ./my-directory -out ./my-directory.pq
```

Параметры:

- `-src` — исходная директория (обязательный);
- `-out` — путь выходного архива с расширением `.pq` (обязательный);
- `-name` — имя архива в метаданных; по умолчанию имя исходной директории;
- `-owner` — владелец архива;
- `-priority` — приоритет архива.

Выходной архив должен находиться вне исходной директории, чтобы не попасть в собственный набор входных файлов. Сборка использует `packq.WritePQ`, поэтому Zstandard-словарь при необходимости строится автоматически.

Сборка отдельного исполняемого файла:

```sh
go build -o packdir ./packdir
```

## Проверка

Тесты каждого модуля запускаются отдельно из соответствующего каталога:

```sh
cd diff && go test ./...
cd pack && go test ./...
cd slfdata && go test ./...
cd buildtool && go test ./internal/bt/
```


## tools/diff_validate — проверка diff/patch

Команда рекурсивно проверяет все файлы с расширением `.diff` и `.patch` в указанном каталоге. Сначала проверяются счётчики строк каждого hunk (старые/новые строки), затем весь файл передаётся парсеру `go-gitdiff`.

Запуск из каталога `Blue.Buildtool/tools`:

```sh
go run ./diff_validate -src ../../Blue.Meloncore/diff
```

Параметры:

- `-src` — каталог для рекурсивного поиска; по умолчанию текущий каталог.

Для каждого файла выводится `[OK]` или `[ERROR]` с номером строки и причиной. Код завершения равен 0, если все найденные патчи прошли проверку; 1 — если есть ошибки или не найдено ни одного патча.

Сборка отдельного исполняемого файла:

```sh
go build -o diff_validate ./diff_validate
```
