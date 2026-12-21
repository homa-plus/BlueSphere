package bt

import (
	"fmt"
	"io/fs"
	"os"
	"path/filepath"
	"regexp"
	"sort"
	"strings"
)

// VersionToken — подстановка в пути core, которая соответствует версии в имени файла.
const VersionToken = "%version%"

// ResolveCore находит главный файл по шаблону, например server-%version%.pq.
// Возвращает путь к файлу и версию, извлечённую из имени. Без %version% версия пустая.
// Подходящих файлов должно быть ровно один.
func ResolveCore(pattern string) (string, string, error) {
	if !strings.Contains(pattern, VersionToken) {
		if _, err := os.Stat(pattern); err != nil {
			return "", "", fmt.Errorf("core: %w", err)
		}
		return pattern, "", nil
	}

	dir, base := filepath.Split(pattern)
	if strings.Contains(dir, VersionToken) {
		return "", "", fmt.Errorf("core %s: %s допустим только в имени файла", pattern, VersionToken)
	}
	parts := strings.Split(base, VersionToken)
	if len(parts) != 2 {
		return "", "", fmt.Errorf("core %s: %s должен встречаться ровно один раз", pattern, VersionToken)
	}
	re := regexp.MustCompile("^" + regexp.QuoteMeta(parts[0]) + "(.+)" + regexp.QuoteMeta(parts[1]) + "$")

	matches, err := filepath.Glob(strings.ReplaceAll(pattern, VersionToken, "*"))
	if err != nil {
		return "", "", fmt.Errorf("core %s: %w", pattern, err)
	}
	var found, versions []string
	for _, m := range matches {
		fi, err := os.Stat(m)
		if err != nil || !fi.Mode().IsRegular() {
			continue
		}
		if sub := re.FindStringSubmatch(filepath.Base(m)); sub != nil {
			found = append(found, m)
			versions = append(versions, sub[1])
		}
	}
	switch len(found) {
	case 0:
		return "", "", fmt.Errorf("core: файл по шаблону %s не найден", pattern)
	case 1:
		return found[0], versions[0], nil
	default:
		return "", "", fmt.Errorf("core: по шаблону %s найдено несколько версий: %s",
			pattern, strings.Join(versions, ", "))
	}
}

// DiscoverPlugins рекурсивно собирает *.pq из каталога dir, кроме файла exclude.
// Порядок — по имени файла.
func DiscoverPlugins(dir, exclude string) ([]string, error) {
	absExclude, err := filepath.Abs(exclude)
	if err != nil {
		return nil, err
	}
	var files []string
	err = filepath.WalkDir(dir, func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.IsDir() || filepath.Ext(p) != ".pq" {
			return nil
		}
		abs, err := filepath.Abs(p)
		if err != nil {
			return err
		}
		if abs != absExclude {
			files = append(files, p)
		}
		return nil
	})
	if err != nil {
		return nil, fmt.Errorf("plugins: %w", err)
	}
	sort.Slice(files, func(i, j int) bool {
		bi, bj := filepath.Base(files[i]), filepath.Base(files[j])
		if bi != bj {
			return bi < bj
		}
		return files[i] < files[j]
	})
	return files, nil
}
