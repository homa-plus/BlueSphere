package bt

import (
	"strings"
	"testing"
)

func mkPkg(t *testing.T, id, version string, priority int, deps ...Dependency) *Package {
	t.Helper()
	ver, err := ParseVersion(version)
	if err != nil {
		t.Fatal(err)
	}
	role := RolePlugin
	if id == "core" {
		role = RoleCore
	}
	return &Package{
		ID:       id,
		Role:     role,
		Ver:      ver,
		Manifest: &Manifest{ID: id, Version: version, Priority: priority, Dependencies: deps},
	}
}

func ids(pkgs []*Package) string {
	var s []string
	for _, p := range pkgs {
		s = append(s, p.ID)
	}
	return strings.Join(s, ",")
}

func TestResolveOrderDependenciesFirst(t *testing.T) {
	core := mkPkg(t, "core", "1.0.0", 500)
	net := mkPkg(t, "network", "2.1.0", 900)
	app := mkPkg(t, "app", "0.1.0", 1, Dependency{ID: "network", Version: "^2.0.0"})
	order, err := ResolveOrder([]*Package{app, core, net})
	if err != nil {
		t.Fatal(err)
	}
	// app имеет самый малый priority, но должен ждать network.
	if got := ids(order); got != "core,network,app" {
		t.Fatalf("порядок %s", got)
	}
}

func TestResolveOrderPriorityThenVersionThenID(t *testing.T) {
	a := mkPkg(t, "b-plugin", "1.0.0", 10)
	b := mkPkg(t, "a-plugin", "1.0.0", 10)
	c := mkPkg(t, "c-plugin", "0.9.0", 10)
	d := mkPkg(t, "d-plugin", "5.0.0", 5)
	order, err := ResolveOrder([]*Package{a, b, c, d})
	if err != nil {
		t.Fatal(err)
	}
	if got := ids(order); got != "d-plugin,c-plugin,a-plugin,b-plugin" {
		t.Fatalf("порядок %s", got)
	}
}

func TestResolveOrderErrors(t *testing.T) {
	cases := map[string][]*Package{
		"missing dependency": {
			mkPkg(t, "app", "1.0.0", 0, Dependency{ID: "absent", Version: "*"}),
		},
		"version mismatch": {
			mkPkg(t, "net", "1.0.0", 0),
			mkPkg(t, "app", "1.0.0", 0, Dependency{ID: "net", Version: "^2.0.0"}),
		},
		"cycle": {
			mkPkg(t, "x", "1.0.0", 0, Dependency{ID: "y", Version: "*"}),
			mkPkg(t, "y", "1.0.0", 0, Dependency{ID: "x", Version: "*"}),
		},
		"duplicate id": {
			mkPkg(t, "x", "1.0.0", 0),
			mkPkg(t, "x", "2.0.0", 0),
		},
	}
	for name, pkgs := range cases {
		if _, err := ResolveOrder(pkgs); err == nil {
			t.Errorf("%s: ожидалась ошибка", name)
		}
	}
}
