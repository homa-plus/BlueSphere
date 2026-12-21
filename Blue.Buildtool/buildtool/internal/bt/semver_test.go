package bt

import "testing"

func TestConstraints(t *testing.T) {
	cases := []struct {
		expr string
		ver  string
		want bool
	}{
		{"^2.0.0", "2.0.0", true},
		{"^2.0.0", "2.9.1", true},
		{"^2.0.0", "3.0.0", false},
		{"^2.0.0", "1.9.9", false},
		{"^0.2.3", "0.2.9", true},
		{"^0.2.3", "0.3.0", false},
		{"^0.0.3", "0.0.4", false},
		{"~1.2.3", "1.2.9", true},
		{"~1.2.3", "1.3.0", false},
		{"~1", "1.9.0", true},
		{"~1", "2.0.0", false},
		{">=1.0.0 <2.0.0", "1.5.0", true},
		{">=1.0.0,<2.0.0", "2.0.0", false},
		{">1.0.0", "1.0.0", false},
		{"<=1.0.0", "1.0.0", true},
		{"1.2.0", "1.2.0", true},
		{"=1.2.0", "1.2.1", false},
		{"", "9.9.9", true},
		{"*", "0.0.1", true},
		{"^2.0.0", "2.0.0-rc.1", false}, // pre-release меньше релиза
	}
	for _, c := range cases {
		con, err := ParseConstraint(c.expr)
		if err != nil {
			t.Fatalf("ParseConstraint(%q): %v", c.expr, err)
		}
		v, err := ParseVersion(c.ver)
		if err != nil {
			t.Fatalf("ParseVersion(%q): %v", c.ver, err)
		}
		if got := con(v); got != c.want {
			t.Errorf("%q против %s: получено %v, нужно %v", c.expr, c.ver, got, c.want)
		}
	}
}

func TestParseConstraintErrors(t *testing.T) {
	for _, expr := range []string{"^x", ">=", "1.2.3.4"} {
		if _, err := ParseConstraint(expr); err == nil {
			t.Errorf("ParseConstraint(%q): ожидалась ошибка", expr)
		}
	}
}

func TestVersionCompare(t *testing.T) {
	a, _ := ParseVersion("1.10.0")
	b, _ := ParseVersion("1.9.0")
	if a.Compare(b) <= 0 {
		t.Fatal("1.10.0 должна быть больше 1.9.0")
	}
}
