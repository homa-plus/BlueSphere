package bt

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strings"
	"time"
)

// PatchFunc применяет патч к содержимому файла и возвращает результат.
type PatchFunc func(src, patch []byte) ([]byte, error)

// DiffSuffixes — расширения файлов патчей в каталоге diff.
var diffSuffixes = []string{".diff", ".patch"}

// ApplyDiffs применяет патчи непосредственно из архивов пакетов (шаг 5.3).
// Файл diff/<путь>.diff патчит source/<путь> того же пакета. Если исходника нет,
// патч получает пустой вход — так создаются новые файлы. Патчи не извлекаются
// в buildDir: Entry.Read распаковывает каждый патч только в момент применения.
func ApplyDiffs(buildDir string, order []*Package, apply PatchFunc, say Printer) error {
	for _, p := range order {
		entries := append([]Entry(nil), p.Entries...)
		sort.Slice(entries, func(i, j int) bool {
			return entries[i].Name < entries[j].Name
		})

		for _, e := range entries {
			name, err := cleanEntryName(e.Name)
			if err != nil {
				return fmt.Errorf("%s: %w", p.ID, err)
			}
			if !strings.HasPrefix(name, "diff/") || !isDiffSuffix(filepath.Ext(name)) {
				continue
			}
			ext := filepath.Ext(name)
			rel := strings.TrimPrefix(name, "diff/")
			target := filepath.Join(buildDir, p.ID, "source", filepath.FromSlash(strings.TrimSuffix(rel, ext)))

			patch, err := e.Read()
			if err != nil {
				return fmt.Errorf("%s: reading diff %s: %w", p.ID, rel, err)
			}
			// CreationTime исходника нужно прочитать до перезаписи.
			var sourceCreated time.Time
			if info, statErr := os.Stat(target); statErr == nil {
				sourceCreated = FileCreationTime(info)
			} else if !errors.Is(statErr, fs.ErrNotExist) {
				return fmt.Errorf("%s: diff %s: stat source: %w", p.ID, rel, statErr)
			}

			src, err := os.ReadFile(target)
			if errors.Is(err, fs.ErrNotExist) {
				src = nil
			} else if err != nil {
				return fmt.Errorf("%s: diff %s: reading source: %w", p.ID, rel, err)
			}

			out, err := apply(src, patch)
			if err != nil {
				return fmt.Errorf("%s: diff %s: %w", p.ID, rel, err)
			}
			if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
				return fmt.Errorf("%s: diff %s: creating directory: %w", p.ID, rel, err)
			}
			if err := os.WriteFile(target, out, 0o644); err != nil {
				return fmt.Errorf("%s: diff %s: writing result: %w", p.ID, rel, err)
			}
			created := laterTime(p.Timestamp, sourceCreated)
			if !created.IsZero() {
				if err := setFileCreationTime(target, created); err != nil {
					return fmt.Errorf("%s: diff %s: setting creation time: %w", p.ID, rel, err)
				}
			}
			say(3, "applied diff %s: %s", p.ID, filepath.ToSlash(rel))
		}
	}
	return nil
}

func isDiffSuffix(ext string) bool {
	for _, s := range diffSuffixes {
		if ext == s {
			return true
		}
	}
	return false
}
