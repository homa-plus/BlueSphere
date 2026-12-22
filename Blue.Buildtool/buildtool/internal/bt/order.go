package bt

import (
	"fmt"
	"sort"
	"strings"
)

// ResolveOrder проверяет зависимости и возвращает порядок применения.
// Сначала идут пакеты, от которых зависят другие. Среди готовых к применению
// раньше идёт пакет с меньшим priority, затем с меньшей версией, затем по id.
func ResolveOrder(pkgs []*Package) ([]*Package, error) {
	byID := make(map[string]*Package, len(pkgs))
	for _, p := range pkgs {
		if _, dup := byID[p.ID]; dup {
			return nil, fmt.Errorf("package %s appears more than once", p.ID)
		}
		byID[p.ID] = p
	}

	pending := make(map[string]int, len(pkgs)) // сколько зависимостей ещё не применено
	dependents := make(map[string][]string)    // зависимость -> пакеты, которые от неё зависят
	for _, p := range pkgs {
		for _, d := range p.Manifest.Dependencies {
			dep, ok := byID[d.ID]
			if !ok {
				return nil, fmt.Errorf("%s: dependency %s was not found", p.ID, d.ID)
			}
			c, err := ParseConstraint(d.Version)
			if err != nil {
				return nil, fmt.Errorf("%s: dependency %s: %w", p.ID, d.ID, err)
			}
			if !c(dep.Ver) {
				return nil, fmt.Errorf("%s: requires %s %q, found %s", p.ID, d.ID, d.Version, dep.Ver)
			}
			pending[p.ID]++
			dependents[d.ID] = append(dependents[d.ID], p.ID)
		}
	}

	var ready []*Package
	for _, p := range pkgs {
		if pending[p.ID] == 0 {
			ready = append(ready, p)
		}
	}

	order := make([]*Package, 0, len(pkgs))
	for len(ready) > 0 {
		sort.SliceStable(ready, func(i, j int) bool { return lessPackage(ready[i], ready[j]) })
		cur := ready[0]
		ready = ready[1:]
		order = append(order, cur)
		for _, id := range dependents[cur.ID] {
			pending[id]--
			if pending[id] == 0 {
				ready = append(ready, byID[id])
			}
		}
	}

	if len(order) != len(pkgs) {
		var stuck []string
		for _, p := range pkgs {
			if pending[p.ID] > 0 {
				stuck = append(stuck, p.ID)
			}
		}
		sort.Strings(stuck)
		return nil, fmt.Errorf("cyclic dependency between packages: %s", strings.Join(stuck, ", "))
	}
	return order, nil
}

func lessPackage(a, b *Package) bool {
	if a.Manifest.Priority != b.Manifest.Priority {
		return a.Manifest.Priority < b.Manifest.Priority
	}
	if c := a.Ver.Compare(b.Ver); c != 0 {
		return c < 0
	}
	return a.ID < b.ID
}
