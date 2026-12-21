package bt

import (
	"errors"
	"fmt"
	"strconv"
	"strings"
)

// Version — версия major.minor.patch[-pre].
type Version struct {
	Major, Minor, Patch int
	Pre                 string
}

// Compare возвращает -1, 0 или 1. Версия с pre-release меньше той же версии без него.
func (v Version) Compare(o Version) int {
	pairs := [3][2]int{{v.Major, o.Major}, {v.Minor, o.Minor}, {v.Patch, o.Patch}}
	for _, p := range pairs {
		if p[0] != p[1] {
			if p[0] < p[1] {
				return -1
			}
			return 1
		}
	}
	switch {
	case v.Pre == o.Pre:
		return 0
	case v.Pre == "":
		return 1
	case o.Pre == "":
		return -1
	case v.Pre < o.Pre:
		return -1
	default:
		return 1
	}
}

func (v Version) String() string {
	s := fmt.Sprintf("%d.%d.%d", v.Major, v.Minor, v.Patch)
	if v.Pre != "" {
		s += "-" + v.Pre
	}
	return s
}

// parseParts разбирает версию или её начало ("2", "2.1") и возвращает число заданных частей.
func parseParts(s string) (Version, int, error) {
	var v Version
	s = strings.TrimPrefix(strings.TrimSpace(s), "v")
	if i := strings.IndexByte(s, '+'); i >= 0 {
		s = s[:i]
	}
	if i := strings.IndexByte(s, '-'); i >= 0 {
		v.Pre = s[i+1:]
		s = s[:i]
		if v.Pre == "" {
			return v, 0, errors.New("пустой pre-release")
		}
	}
	if s == "" {
		return v, 0, errors.New("пустая версия")
	}
	parts := strings.Split(s, ".")
	if len(parts) > 3 {
		return v, 0, fmt.Errorf("неверная версия %q", s)
	}
	nums := make([]int, 3)
	for i, p := range parts {
		n, err := strconv.Atoi(p)
		if err != nil || n < 0 {
			return v, 0, fmt.Errorf("неверная версия %q", s)
		}
		nums[i] = n
	}
	v.Major, v.Minor, v.Patch = nums[0], nums[1], nums[2]
	return v, len(parts), nil
}

// ParseVersion разбирает полную версию major.minor.patch.
func ParseVersion(s string) (Version, error) {
	v, parts, err := parseParts(s)
	if err != nil {
		return Version{}, err
	}
	if parts != 3 {
		return Version{}, fmt.Errorf("версия %q: нужны major.minor.patch", s)
	}
	return v, nil
}

// Constraint проверяет версию на соответствие ограничению.
type Constraint func(Version) bool

// ParseConstraint разбирает ограничение зависимости. Поддерживаются:
// пусто или "*" (любая версия), точная версия ("1.2.0", "=1.2.0"),
// ">=", "<=", ">", "<", "^" и "~". Несколько условий перечисляются через пробел или запятую.
func ParseConstraint(expr string) (Constraint, error) {
	expr = strings.TrimSpace(expr)
	if expr == "" || expr == "*" {
		return func(Version) bool { return true }, nil
	}
	terms := strings.FieldsFunc(expr, func(r rune) bool { return r == ',' || r == ' ' || r == '\t' })
	checks := make([]Constraint, 0, len(terms))
	for _, t := range terms {
		c, err := parseTerm(t)
		if err != nil {
			return nil, err
		}
		checks = append(checks, c)
	}
	return func(v Version) bool {
		for _, c := range checks {
			if !c(v) {
				return false
			}
		}
		return true
	}, nil
}

func parseTerm(t string) (Constraint, error) {
	op := ""
	for _, cand := range []string{">=", "<=", ">", "<", "^", "~", "="} {
		if strings.HasPrefix(t, cand) {
			op = cand
			break
		}
	}
	base, parts, err := parseParts(t[len(op):])
	if err != nil {
		return nil, fmt.Errorf("ограничение %q: %w", t, err)
	}
	switch op {
	case "^":
		upper := caretUpper(base, parts)
		return func(v Version) bool { return v.Compare(base) >= 0 && v.Compare(upper) < 0 }, nil
	case "~":
		upper := tildeUpper(base, parts)
		return func(v Version) bool { return v.Compare(base) >= 0 && v.Compare(upper) < 0 }, nil
	case ">=":
		return func(v Version) bool { return v.Compare(base) >= 0 }, nil
	case "<=":
		return func(v Version) bool { return v.Compare(base) <= 0 }, nil
	case ">":
		return func(v Version) bool { return v.Compare(base) > 0 }, nil
	case "<":
		return func(v Version) bool { return v.Compare(base) < 0 }, nil
	default: // "", "="
		return func(v Version) bool { return v.Compare(base) == 0 }, nil
	}
}

// caretUpper — верхняя граница для ^: не меняется первая ненулевая часть.
func caretUpper(base Version, parts int) Version {
	switch {
	case base.Major > 0 || parts == 1:
		return Version{Major: base.Major + 1}
	case base.Minor > 0 || parts == 2:
		return Version{Minor: base.Minor + 1}
	default:
		return Version{Patch: base.Patch + 1}
	}
}

// tildeUpper — верхняя граница для ~: при заданном minor меняется только patch.
func tildeUpper(base Version, parts int) Version {
	if parts == 1 {
		return Version{Major: base.Major + 1}
	}
	return Version{Major: base.Major, Minor: base.Minor + 1}
}
