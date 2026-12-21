package bt

import (
	"errors"
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
)

// PatchFunc применяет патч к содержимому файла и возвращает результат.
type PatchFunc func(src, patch []byte) ([]byte, error)

// DiffSuffixes — расширения файлов патчей в каталоге diff.
var diffSuffixes = []string{".diff", ".patch"}

// ApplyDiffs применяет патчи (шаг 5.3). Пакеты идут в порядке применения.
// Файл diff/<путь>.diff патчит source/<путь> того же пакета. Если исходника нет,
// патч получает пустой вход — так создаются новые файлы.
func ApplyDiffs(buildDir string, order []*Package, apply PatchFunc, say Printer) error {
	for _, p := range order {
		diffRoot := filepath.Join(buildDir, p.ID, "diff")
		files, err := listFiles(diffRoot)
		if err != nil {
			return err
		}
		for _, f := range files {
			ext := filepath.Ext(f)
			if !isDiffSuffix(ext) {
				continue
			}
			rel, err := filepath.Rel(diffRoot, f)
			if err != nil {
				return err
			}
			target := filepath.Join(buildDir, p.ID, "source", strings.TrimSuffix(rel, ext))

			patch, err := os.ReadFile(f)
			if err != nil {
				return err
			}
			src, err := os.ReadFile(target)
			if errors.Is(err, fs.ErrNotExist) {
				src = nil
			} else if err != nil {
				return err
			}

			out, err := apply(src, patch)
			if err != nil {
				return fmt.Errorf("%s: патч %s: %w", p.ID, rel, err)
			}
			if err := os.MkdirAll(filepath.Dir(target), 0o755); err != nil {
				return err
			}
			if err := os.WriteFile(target, out, 0o644); err != nil {
				return err
			}
			say("применён diff %s: %s", p.ID, filepath.ToSlash(rel))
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
