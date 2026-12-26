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
	scanner.Buffer(make([]byte, 64*1024), 4*1024*1024)

	for scanner.Scan() {
		line := strings.TrimSuffix(scanner.Text(), "\r")
		line = trimUnescapedTrailingSpaces(line)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}

		rule := Rule{}
		// Экранированный символ ! или #.
		if strings.HasPrefix(line, `\!`) || strings.HasPrefix(line, `\#`) {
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

// trimUnescapedTrailingSpaces implements gitignore's trailing-space rule:
// unescaped spaces are stripped, while a space preceded by an odd number of
// backslashes is part of the pattern.
func trimUnescapedTrailingSpaces(line string) string {
	for len(line) > 0 && line[len(line)-1] == ' ' {
		backslashes := 0
		for i := len(line) - 2; i >= 0 && line[i] == '\\'; i-- {
			backslashes++
		}
		if backslashes%2 == 1 {
			break
		}
		line = line[:len(line)-1]
	}
	return line
}

// Match возвращает true, если путь нужно игнорировать.
func (g *GitIgnore) Match(name string, isDir bool) bool {
	_, ignored := g.Decide(name, isDir)
	return ignored
}

// Decide сообщает, совпало ли хоть одно правило с путем (matched) и,
// если совпало, нужно ли игнорировать путь (ignored). Последнее совпавшее
// правило побеждает, как в git.
func (g *GitIgnore) Decide(name string, isDir bool) (matched, ignored bool) {
	name = strings.ReplaceAll(name, "\\", "/")
	name = strings.TrimPrefix(name, "./")
	name = strings.TrimSuffix(name, "/")
	if name == "" || name == "." {
		return false, false
	}

	for _, rule := range g.rules {
		if matchRule(rule, name, isDir) {
			matched = true
			ignored = !rule.Negate
		}
	}
	return matched, ignored
}

func matchRule(rule Rule, name string, isDir bool) bool {
	parts := strings.Split(name, "/")

	// Если совпала директория, игнорируется и всё её содержимое. Поэтому
	// проверяем все родительские директории, а затем сам путь.
	for count := 1; count <= len(parts); count++ {
		candidateIsDir := count < len(parts) || isDir
		if rule.DirOnly && !candidateIsDir {
			continue
		}
		candidate := strings.Join(parts[:count], "/")

		if rule.Anchored || strings.Contains(rule.Pattern, "/") {
			if matchPath(rule.Pattern, candidate) {
				return true
			}
			continue
		}

		// Не привязанное к корню правило без / совпадает с любым компонентом.
		for _, component := range strings.Split(candidate, "/") {
			if ok, _ := path.Match(rule.Pattern, component); ok {
				return true
			}
		}
	}
	return false
}

// matchPath реализует сопоставление путей с поддержкой ** из gitignore.
// В начале и середине шаблона **/ может совпасть с нулём или более
// компонентов; завершающее /** требует хотя бы один компонент и не
// исключает сам родительский каталог.
func matchPath(pattern, name string) bool {
	return matchPathParts(strings.Split(pattern, "/"), strings.Split(name, "/"))
}

func matchPathParts(pattern, name []string) bool {
	if len(pattern) == 0 {
		return len(name) == 0
	}
	if pattern[0] == "**" {
		if len(pattern) == 1 {
			return len(name) > 0
		}
		for i := 0; i <= len(name); i++ {
			if matchPathParts(pattern[1:], name[i:]) {
				return true
			}
		}
		return false
	}
	if len(name) == 0 {
		return false
	}
	ok, err := path.Match(pattern[0], name[0])
	return err == nil && ok && matchPathParts(pattern[1:], name[1:])
}
