package bt

import (
	"fmt"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"strings"
)

// RunTools запускает инструменты манифестов указанной фазы (шаги 5.2 и 5.3).
// Пакеты идут в порядке применения, инструменты внутри пакета — в порядке манифеста.
//
// Если в args есть {file_name}, инструмент запускается для каждого файла из
// source/ целевых пакетов. Иначе — один раз на каждый целевой пакет.
// Рабочий каталог — корень пакета-владельца.
func RunTools(r *Runner, buildDir string, order []*Package, phase string, say Printer) error {
	for _, owner := range order {
		for _, tool := range owner.Manifest.Tools {
			if tool.Phase != phase {
				continue
			}
			if err := runTool(r, buildDir, owner, tool, order, say); err != nil {
				return err
			}
		}
	}
	return nil
}

func runTool(r *Runner, buildDir string, owner *Package, tool Tool, order []*Package, say Printer) error {
	ownerDir := filepath.Join(buildDir, owner.ID)
	toolPath := filepath.Join(ownerDir, filepath.FromSlash(tool.Path))
	if _, err := os.Stat(toolPath); err != nil {
		return fmt.Errorf("инструмент %s/%s: %w", owner.ID, tool.Name, err)
	}

	prefix, cleanup, err := toolPrefix(r, toolPath)
	if err != nil {
		return fmt.Errorf("инструмент %s/%s: %w", owner.ID, tool.Name, err)
	}
	defer cleanup()

	perFile := hasPlaceholder(tool.Args, "{file_name}")
	for _, target := range targetsFor(tool.Apply, owner, order) {
		sourceDir := filepath.Join(buildDir, target.ID, "source")
		if !perFile {
			repl := newReplacer(map[string]string{
				"{package}":    target.ID,
				"{source_dir}": sourceDir,
				"{build_dir}":  buildDir,
				"{owner}":      owner.ID,
			})
			if err := invoke(r, prefix, tool, repl, ownerDir, owner.ID, target.ID, say); err != nil {
				return err
			}
			continue
		}

		files, err := listFiles(sourceDir)
		if err != nil {
			return err
		}
		for _, f := range files {
			repl := newReplacer(map[string]string{
				"{file_name}":  f,
				"{package}":    target.ID,
				"{source_dir}": sourceDir,
				"{build_dir}":  buildDir,
				"{owner}":      owner.ID,
			})
			if err := invoke(r, prefix, tool, repl, ownerDir, owner.ID, target.ID, say); err != nil {
				return err
			}
		}
	}
	return nil
}

func invoke(r *Runner, prefix []string, tool Tool, repl *strings.Replacer, dir, owner, target string, say Printer) error {
	argv := append([]string{}, prefix...)
	for _, a := range tool.Args {
		argv = append(argv, repl.Replace(a))
	}
	say("инструмент %s/%s: цель %s", owner, tool.Name, target)
	if err := r.exec(argv, dir, r.Stdout, r.Stderr); err != nil {
		return fmt.Errorf("инструмент %s/%s: %w", owner, tool.Name, err)
	}
	return nil
}

// targetsFor возвращает пакеты, на которые действует инструмент (поле apply).
func targetsFor(apply string, owner *Package, order []*Package) []*Package {
	if apply == ApplySelf {
		return []*Package{owner}
	}
	var out []*Package
	for _, p := range order {
		switch {
		case apply == ApplyAll,
			apply == ApplyCore && p.Role == RoleCore,
			apply == ApplyPlugins && p.Role == RolePlugin:
			out = append(out, p)
		}
	}
	return out
}

func hasPlaceholder(args []string, placeholder string) bool {
	for _, a := range args {
		if strings.Contains(a, placeholder) {
			return true
		}
	}
	return false
}

func newReplacer(vars map[string]string) *strings.Replacer {
	pairs := make([]string, 0, 2*len(vars))
	for k, v := range vars {
		pairs = append(pairs, k, v)
	}
	return strings.NewReplacer(pairs...)
}

// toolPrefix возвращает команду запуска файла инструмента по его расширению.
// .rs компилируется во временный каталог; cleanup удаляет его.
func toolPrefix(r *Runner, toolPath string) ([]string, func(), error) {
	noop := func() {}
	switch strings.ToLower(filepath.Ext(toolPath)) {
	case ".py":
		return []string{pythonCommand(), toolPath}, noop, nil
	case ".sh":
		return []string{"sh", toolPath}, noop, nil
	case ".go":
		return []string{"go", "run", toolPath}, noop, nil
	case ".rs":
		tmp, err := os.MkdirTemp("", "buildtool-tool-")
		if err != nil {
			return nil, noop, err
		}
		cleanup := func() { os.RemoveAll(tmp) }
		bin := filepath.Join(tmp, "tool"+exeSuffix())
		if err := r.exec([]string{"rustc", "-o", bin, toolPath}, filepath.Dir(toolPath), r.Stdout, r.Stderr); err != nil {
			cleanup()
			return nil, noop, fmt.Errorf("компиляция %s: %w", toolPath, err)
		}
		return []string{bin}, cleanup, nil
	default:
		return []string{toolPath}, noop, nil
	}
}

func pythonCommand() string {
	if _, err := exec.LookPath("python3"); err == nil {
		return "python3"
	}
	return "python"
}

func exeSuffix() string {
	if runtime.GOOS == "windows" {
		return ".exe"
	}
	return ""
}
