package bt

import (
	"encoding/json"
	"sort"
)

const distinfoFormat = 1

type distFile struct {
	Name  string `json:"name"`
	Size  uint64 `json:"size"`
	CRC32 uint32 `json:"crc32"`
}

type distPackage struct {
	ID           string       `json:"id"`
	Role         string       `json:"role"`
	Version      string       `json:"version"`
	Priority     int          `json:"priority"`
	Dependencies []Dependency `json:"dependencies"`
	Tools        []Tool       `json:"tools"`
	Files        []distFile   `json:"files"`
}

// Distinfo — отпечаток сборки. Строится только из заголовков (манифестов) и
// метаданных файлов архива, без распаковки. Совпадение с вшитым в результат
// distinfo означает, что пересобирать не нужно.
type Distinfo struct {
	Format   int           `json:"format"`
	Core     string        `json:"core"`
	Target   string        `json:"target_version"`
	Build    Step          `json:"build"`
	Order    []string      `json:"order"`
	Packages []distPackage `json:"packages"`
}

// BuildDistinfo формирует distinfo в порядке применения. Результат детерминирован.
func BuildDistinfo(core, target string, build Step, order []*Package) ([]byte, error) {
	d := Distinfo{
		Format: distinfoFormat,
		Core:   core,
		Target: target,
		Build:  build,
	}
	for _, p := range order {
		files := make([]distFile, 0, len(p.Entries))
		for _, e := range p.Entries {
			files = append(files, distFile{Name: e.Name, Size: e.Size, CRC32: e.CRC})
		}
		sort.Slice(files, func(i, j int) bool { return files[i].Name < files[j].Name })
		d.Order = append(d.Order, p.ID)
		d.Packages = append(d.Packages, distPackage{
			ID:           p.ID,
			Role:         p.Role,
			Version:      p.Manifest.Version,
			Priority:     p.Manifest.Priority,
			Dependencies: p.Manifest.Dependencies,
			Tools:        p.Manifest.Tools,
			Files:        files,
		})
	}
	return json.MarshalIndent(d, "", "  ")
}
