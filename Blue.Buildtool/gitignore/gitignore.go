package gitignore

import (
	"bufio"
	"bytes"
	"path"
	"strings"
)

// Rule — одно правило gitignore.
type Rule struct {
	Pattern  string
	Negate   bool
	DirOnly  bool
	Anchored bool
}

// GitIgnore — скомпилированный фильтр.
type GitIgnore struct {
	rules []Rule
}

// New создает фильтр из содержимого .gitignore.
func New(data []byte) (*GitIgnore, error) {
	g := &GitIgnore{}

	scanner := bufio.NewScanner(bytes.NewReader(data))

	for scanner.Scan() {
		line := strings.TrimSpace(scanner.Text())

		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}

		rule := Rule{}

		// Экранированный символ ! или #.
		if strings.HasPrefix(line, `\!`) ||
			strings.HasPrefix(line, `\#`) {
			line = line[1:]
		} else if strings.HasPrefix(line, "!") {
			rule.Negate = true
			line = line[1:]
		}

		if strings.HasSuffix(line, "/") {
			rule.DirOnly = true
			line = strings.TrimSuffix(line, "/")
		}

		if strings.HasPrefix(line, "/") {
			rule.Anchored = true
			line = strings.TrimPrefix(line, "/")
		}

		if line == "" {
			continue
		}

		rule.Pattern = line
		g.rules = append(g.rules, rule)
	}

	if err := scanner.Err(); err != nil {
		return nil, err
	}

	return g, nil
}

// Match возвращает true, если путь нужно игнорировать.
// isDir указывает, является ли проверяемый путь директорией.
func (g *GitIgnore) Match(name string, isDir bool) bool {
	_, ignored := g.Decide(name, isDir)
	return ignored
}

// Decide сообщает, совпало ли хоть одно правило с путем (matched) и,
// если совпало, нужно ли игнорировать путь (ignored). Последнее совпавшее
// правило побеждает, как в git. Нужно, когда несколько фильтров
// накладываются друг на друга (вложенные .gitignore).
func (g *GitIgnore) Decide(name string, isDir bool) (matched, ignored bool) {
	name = strings.ReplaceAll(name, `\`, "/")
	name = strings.TrimPrefix(name, "./")
	name = strings.TrimSuffix(name, "/")

	for _, rule := range g.rules {
		if rule.DirOnly && !isDir {
			continue
		}

		if matchRule(rule, name) {
			matched = true
			ignored = !rule.Negate
		}
	}

	return matched, ignored
}

func matchRule(rule Rule, name string) bool {
	pattern := rule.Pattern

	if rule.Anchored || strings.Contains(pattern, "/") {
		return matchPath(pattern, name)
	}

	// Правило без / применяется к любому компоненту пути.
	for _, part := range strings.Split(name, "/") {
		if ok, _ := path.Match(pattern, part); ok {
			return true
		}
	}

	return false
}

func matchPath(pattern, name string) bool {
	if ok, _ := path.Match(pattern, name); ok {
		return true
	}

	// Поддержка вложенных директорий.
	if strings.HasPrefix(pattern, "**/") {
		return matchPath(strings.TrimPrefix(pattern, "**/"), name)
	}

	// Проверяем родительские директории.
	parts := strings.Split(name, "/")
	for i := 1; i < len(parts); i++ {
		parent := strings.Join(parts[:i], "/")
		if ok, _ := path.Match(pattern, parent); ok {
			return true
		}
	}

	return false
}
