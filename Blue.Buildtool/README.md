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

## Проверка

Тесты каждого модуля запускаются отдельно из соответствующего каталога:

```sh
cd diff && go test ./...
cd pack && go test ./...
cd slfdata && go test ./...
```
