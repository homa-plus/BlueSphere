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
		return nil, fmt.Errorf("manifest.json: invalid ID %q (use Latin letters, digits, dot, _ or -)", m.ID)
	}
	if _, err := ParseVersion(m.Version); err != nil {
		return nil, fmt.Errorf("%s: version: %w", m.ID, err)
	}

	for _, d := range m.Dependencies {
		if d.ID == m.ID {
			return nil, fmt.Errorf("%s: package cannot depend on itself", m.ID)
		}
		if !idPattern.MatchString(d.ID) {
			return nil, fmt.Errorf("%s: invalid dependency ID %q", m.ID, d.ID)
		}
		if _, err := ParseConstraint(d.Version); err != nil {
			return nil, fmt.Errorf("%s: dependency %s: %w", m.ID, d.ID, err)
		}
	}

	names := make(map[string]bool, len(m.Tools))
	for i := range m.Tools {
		t := &m.Tools[i]
		if t.Name == "" {
			return nil, fmt.Errorf("%s: tool name is not set", m.ID)
		}
		if names[t.Name] {
			return nil, fmt.Errorf("%s: tool %s is defined more than once", m.ID, t.Name)
		}
		names[t.Name] = true
		if _, err := cleanEntryName(t.Path); err != nil {
			return nil, fmt.Errorf("%s: tool %s: %w", m.ID, t.Name, err)
		}
		switch t.Phase {
		case PhasePrepare, PhaseGenerate:
		default:
			return nil, fmt.Errorf("%s: tool %s: phase must be %q or %q, got %q",
				m.ID, t.Name, PhasePrepare, PhaseGenerate, t.Phase)
		}
		if t.Apply == "" {
			t.Apply = ApplySelf
		}
		switch t.Apply {
		case ApplySelf, ApplyCore, ApplyPlugins, ApplyAll:
		default:
			return nil, fmt.Errorf("%s: tool %s: apply must be self, core, plugins, or all, got %q",
				m.ID, t.Name, t.Apply)
		}
	}
	return &m, nil
}
