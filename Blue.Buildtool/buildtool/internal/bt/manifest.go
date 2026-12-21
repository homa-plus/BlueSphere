package bt

import (
	"fmt"
	"regexp"
)

// Фазы инструментов: prepare запускается до применения diff, generate — после.
const (
	PhasePrepare  = "prepare"
	PhaseGenerate = "generate"
)

// Цели применения инструмента (поле apply).
const (
	ApplySelf    = "self"    // только сам пакет
	ApplyCore    = "core"    // главный пакет
	ApplyPlugins = "plugins" // все плагины
	ApplyAll     = "all"     // все пакеты
)

// Dependency — зависимость от другого пакета с ограничением версии.
type Dependency struct {
	ID      string `json:"id"`
	Version string `json:"version"`
}

// Tool — инструмент пакета. Path задаётся относительно корня пакета.
// В аргументах доступны подстановки {file_name}, {package}, {source_dir}, {build_dir}, {owner}.
type Tool struct {
	Name  string   `json:"name"`
	Path  string   `json:"path"`
	Phase string   `json:"phase"`
	Apply string   `json:"apply"`
	Args  []string `json:"args"`
}

// Manifest — содержимое manifest.json.
type Manifest struct {
	ID           string       `json:"id"`
	Name         string       `json:"name"`
	Description  string       `json:"description"`
	Version      string       `json:"version"`
	Priority     int          `json:"priority"`
	Dependencies []Dependency `json:"dependencies"`
	Tools        []Tool       `json:"tools"`
}

var idPattern = regexp.MustCompile(`^[A-Za-z0-9][A-Za-z0-9._-]*$`)

// ParseManifest разбирает и проверяет manifest.json.
func ParseManifest(data []byte) (*Manifest, error) {
	var m Manifest
	if err := ParseLenient(data, &m); err != nil {
		return nil, fmt.Errorf("manifest.json: %w", err)
	}
	if !idPattern.MatchString(m.ID) {
		return nil, fmt.Errorf("manifest.json: недопустимый id %q (латиница, цифры, точка, _ и -)", m.ID)
	}
	if _, err := ParseVersion(m.Version); err != nil {
		return nil, fmt.Errorf("%s: version: %w", m.ID, err)
	}

	for _, d := range m.Dependencies {
		if d.ID == m.ID {
			return nil, fmt.Errorf("%s: пакет зависит сам от себя", m.ID)
		}
		if !idPattern.MatchString(d.ID) {
			return nil, fmt.Errorf("%s: недопустимый id зависимости %q", m.ID, d.ID)
		}
		if _, err := ParseConstraint(d.Version); err != nil {
			return nil, fmt.Errorf("%s: зависимость %s: %w", m.ID, d.ID, err)
		}
	}

	names := make(map[string]bool, len(m.Tools))
	for i := range m.Tools {
		t := &m.Tools[i]
		if t.Name == "" {
			return nil, fmt.Errorf("%s: у инструмента не задан name", m.ID)
		}
		if names[t.Name] {
			return nil, fmt.Errorf("%s: инструмент %s описан дважды", m.ID, t.Name)
		}
		names[t.Name] = true
		if _, err := cleanEntryName(t.Path); err != nil {
			return nil, fmt.Errorf("%s: инструмент %s: %w", m.ID, t.Name, err)
		}
		switch t.Phase {
		case PhasePrepare, PhaseGenerate:
		default:
			return nil, fmt.Errorf("%s: инструмент %s: phase должна быть %q или %q, а не %q",
				m.ID, t.Name, PhasePrepare, PhaseGenerate, t.Phase)
		}
		if t.Apply == "" {
			t.Apply = ApplySelf
		}
		switch t.Apply {
		case ApplySelf, ApplyCore, ApplyPlugins, ApplyAll:
		default:
			return nil, fmt.Errorf("%s: инструмент %s: apply должна быть self, core, plugins или all, а не %q",
				m.ID, t.Name, t.Apply)
		}
	}
	return &m, nil
}
