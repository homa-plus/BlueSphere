package bt

import (
	"fmt"
	"time"
	"path"
	"strings"
)

const (
	RoleCore     = "core"
	RolePlugin   = "plugin"
	ManifestName = "manifest.json"
)

// Entry — файл внутри .pq-архива.
type Entry struct {
	Name string                 // путь внутри архива, через «/»
	Size uint64                 // размер распакованного файла
	CRC  uint32                 // crc32 сохранённых (сжатых) данных
	Read func() ([]byte, error) // читает и распаковывает файл
}

// Package — загруженный .pq: манифест и содержимое.
type Package struct {
	ID       string
	Role     string
	File      string
	Timestamp time.Time
	Ver       Version
	Manifest *Manifest
	Entries  []Entry
}

// cleanEntryName приводит имя файла архива к виду без «..» и абсолютных путей.
func cleanEntryName(name string) (string, error) {
	clean := path.Clean(strings.ReplaceAll(name, "\\", "/"))
	if clean == "." || clean == ".." || strings.HasPrefix(clean, "../") || path.IsAbs(clean) {
		return "", fmt.Errorf("invalid archive path: %q", name)
	}
	return clean, nil
}

// LoadPackage разбирает манифест пакета и проверяет, что инструменты есть в архиве.
func LoadPackage(role, file string, entries []Entry) (*Package, error) {
	names := make(map[string]bool, len(entries))
	var manifestEntry *Entry
	for i := range entries {
		name, err := cleanEntryName(entries[i].Name)
		if err != nil {
			return nil, fmt.Errorf("%s: %w", file, err)
		}
		if names[name] {
			return nil, fmt.Errorf("%s: file %s appears more than once", file, name)
		}
		names[name] = true
		if name == ManifestName {
			manifestEntry = &entries[i]
		}
	}
	if manifestEntry == nil {
		return nil, fmt.Errorf("%s: archive does not contain %s", file, ManifestName)
	}

	data, err := manifestEntry.Read()
	if err != nil {
		return nil, fmt.Errorf("%s: reading %s: %w", file, ManifestName, err)
	}
	man, err := ParseManifest(data)
	if err != nil {
		return nil, fmt.Errorf("%s: %w", file, err)
	}
	for _, t := range man.Tools {
		clean, _ := cleanEntryName(t.Path)
		if !names[clean] {
			return nil, fmt.Errorf("%s: tool %s: file %s was not found in the archive", man.ID, t.Name, t.Path)
		}
	}
	ver, err := ParseVersion(man.Version)
	if err != nil {
		return nil, fmt.Errorf("%s: %w", man.ID, err)
	}
	return &Package{
		ID:       man.ID,
		Role:     role,
		File:     file,
		Ver:      ver,
		Manifest: man,
		Entries:  entries,
	}, nil
}
