// Команда buildtool собирает проект из .pq-пакетов по конфигурации (см. README).
//
// Порядок работы:
//  1. читает конфигурацию: встроенную (selfdata), иначе config.json;
//  2. запускает check_env (и setup_env при необходимости);
//  3. находит core и plugins, читает манифесты и строит distinfo;
//  4. сравнивает distinfo с вшитым в результат сборки: при совпадении сразу run;
//  5. иначе монтирует пакеты как виртуальную ФС (при неудаче использует старую
//     распаковку), применяет prepare-инструменты, diff и generate-инструменты,
//     запускает build, копирует результат в dist и вшивает distinfo;
//  6. запускает run.
package main

import (
	"errors"
	"flag"
	"fmt"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"time"

	"buildtool/internal/bt"
)

func main() {
	if err := run(); err != nil {
		fmt.Fprintln(os.Stderr, "buildtool:", err)
		os.Exit(1)
	}
}

// lockedWriter защищает общий лог от одновременной записи из нескольких горутин.
type lockedWriter struct {
	mu *sync.Mutex
	w  io.Writer
}

func (l lockedWriter) Write(p []byte) (int, error) {
	l.mu.Lock()
	defer l.mu.Unlock()
	return l.w.Write(p)
}

func run() error {
	cfgPath := flag.String("config", "", "configuration file instead of the embedded one (default: embedded, then config.json)")
	profileName := flag.String("profile", bt.DefaultProfile, "profile from command")
	force := flag.Bool("force", false, "rebuild even if distinfo matches")
	noRun := flag.Bool("no-run", false, "build only, do not run")
	logLvl := flag.Int("log-lvl", 0, "Logging lvl")
	enableVrFs := flag.Bool("vr-fs", true, "Enable virtual filesystem")

	codeBluesphere := *flag.Int("blu", -1, "Bluesphere")

	//0 - только системные
	//3 - базовая отладочная информация
	//4 - дополнительная отладочная информация

	flag.Parse()

	cfg, source, err := bt.LoadConfig(*cfgPath, readEmbeddedConfig)
	if err != nil {
		return err
	}
	prof, err := cfg.SelectProfile(*profileName)
	if err != nil {
		return err
	}

	cwd, err := os.Getwd()
	if err != nil {
		return err
	}
	buildDir, err := filepath.Abs(cfg.Build)
	if err != nil {
		return err
	}
	distDir, err := filepath.Abs(cfg.Dist)
	if err != nil {
		return err
	}
	logPath, err := filepath.Abs(cfg.LogBuild)
	if err != nil {
		return err
	}
	for _, dir := range []string{buildDir, distDir, filepath.Dir(logPath)} {
		if err := os.MkdirAll(dir, 0o755); err != nil {
			return err
		}
	}
	logFile, err := os.Create(logPath) // лог каждого запуска начинается заново
	if err != nil {
		return err
	}
	defer logFile.Close()

	var mu sync.Mutex
	out := lockedWriter{&mu, io.MultiWriter(os.Stdout, logFile)}
	errOut := lockedWriter{&mu, io.MultiWriter(os.Stderr, logFile)}

	onRestarted := (codeBluesphere == 2)

	say := func(lvl int, format string, args ...any) {
		if lvl <= *logLvl && !onRestarted {
			fmt.Fprintf(out, format+"\n", args...)
		}
	}

	say(-1, "buildtool, launch %s", time.Now().Format(time.RFC3339))
	say(-1, "configuration: %s, profile: %s", source, *profileName)

	env := append(os.Environ(), "BT_BUILD="+buildDir, "BT_DIST="+distDir, "BT_PROFILE="+*profileName)
	r := &bt.Runner{Stdout: out, Stderr: errOut, Env: env}

	if err := bt.EnsureEnv(r, prof, cwd, say); err != nil {
		return err
	}

	if onRestarted {
		return r.Interactive(prof.Run.Command, distDir)
	}

	// Шаг 2: главный файл и плагины. Core идёт первым, плагины — по имени файла.
	corePath, coreVersion, err := bt.ResolveCore(cfg.Core)
	if err != nil {
		return err
	}
	pluginPaths, err := bt.DiscoverPlugins(cfg.Plugins, corePath)
	if err != nil {
		return err
	}
	core, err := loadPQ(corePath, bt.RoleCore)
	if err != nil {
		return err
	}
	if coreVersion != "" && core.Manifest.Version != coreVersion {
		say(-1, "Warning: version in name %s (%s) does not match manifest (%s)",
			filepath.Base(corePath), coreVersion, core.Manifest.Version)
	}
	pkgs := []*bt.Package{core}
	for _, path := range pluginPaths {
		p, err := loadPQ(path, bt.RolePlugin)
		if err != nil {
			return err
		}
		pkgs = append(pkgs, p)
	}

	order, err := bt.ResolveOrder(pkgs)
	if err != nil {
		return err
	}
	info, err := bt.BuildDistinfo(filepath.Base(corePath), coreVersion, prof.Build, order)
	if err != nil {
		return err
	}
	say(4, "procedure for application: %s", strings.Join(packageIDs(order), " -> "))

	// Шаги 3–4: сравнение с вшитым distinfo результата.
	artifact := filepath.Join(distDir, filepath.Base(prof.Build.Result))
	if *force || !embeddedEquals(artifact, info) {
		say(0, "distinfo does not match the result, or the result is missing; building...")
		if err := build(r, prof, *enableVrFs, buildDir, distDir, pkgs, order, info, say); err != nil {
			return err
		}
	} else {
		say(3, "distinfo matches %s, no build needed", artifact)
	}

	if *noRun {
		return nil
	}

	if codeBluesphere == 0 {
		os.Exit(7702)
		return nil
	}

	r.Env = append(r.Env, "BT_ARTIFACT="+artifact)

	say(3, "launch: %s", prof.Run.Command)
	return r.Interactive(prof.Run.Command, distDir)
}

// build пытается открыть пакеты через WinFsp/cgofuse. При любой ошибке
// инициализации или монтирования возвращается к прежней физической распаковке.
func build(r *bt.Runner, prof bt.Profile, enableVrFs bool, buildDir, distDir string, pkgs, order []*bt.Package, info []byte, say bt.Printer) (resultErr error) {
	var mounted *mountedPQFS
	var err error

	if enableVrFs {
		mounted, err = mountPQFS(buildDir, pkgs)
	}

	if !enableVrFs || err != nil {
		if !enableVrFs {
			say(-1, "virtual filesystem unavailable: %v; falling back to package extraction", err)
		}

		if err := unpackTree(buildDir); err != nil {
			return fmt.Errorf("unpacking build cache: %w", err)
		}
		return buildInDir(r, prof, buildDir, distDir, pkgs, order, info, say, true, nil)
	}
	defer func() {
		if err := mounted.Close(); err != nil && resultErr == nil {
			resultErr = fmt.Errorf("unmounting package filesystem: %w", err)
		}
	}()

	workDir := mounted.mountpoint
	previousEnv := r.Env
	r.Env = setBuildDirEnv(r.Env, workDir)
	defer func() {
		r.Env = previousEnv
	}()
	say(3, "package filesystem mounted: %s", workDir)
	return buildInDir(r, prof, workDir, distDir, pkgs, order, info, say, false, mounted.pin)
}

func setBuildDirEnv(env []string, buildDir string) []string {
	result := make([]string, 0, len(env)+1)
	replaced := false
	for _, value := range env {
		if strings.HasPrefix(value, "BT_BUILD=") {
			if !replaced {
				result = append(result, "BT_BUILD="+buildDir)
				replaced = true
			}
			continue
		}
		result = append(result, value)
	}
	if !replaced {
		result = append(result, "BT_BUILD="+buildDir)
	}
	return result
}

// buildInDir содержит общий pipeline для виртуального и legacy-режимов.
// В виртуальном режиме записи в mountpoint сохраняются в обычном buildDir,
// а при последующем чтении имеют приоритет над данными .pq.
func buildInDir(r *bt.Runner, prof bt.Profile, workDir, distDir string, pkgs, order []*bt.Package, info []byte, say bt.Printer, extract bool, pin func(map[string]time.Time)) error {
	if extract {
		if err := bt.WritePackages(workDir, pkgs, say); err != nil {
			return err
		}
	}
	if err := bt.RunTools(r, workDir, order, bt.PhasePrepare, say); err != nil {
		return err
	}
	// До применения патчей запоминаем CreationTime исходника через текущий view.
	// На смонтированной ФС os.Stat получает его из атрибутов, возвращённых Getattr.
	patchTimes, err := diffCreationTimes(workDir, order)
	if err != nil {
		return err
	}
	// ApplyDiffs меняет только содержимое. Виртуальная ФС сама отдаст нужные
	// временные атрибуты через Getattr, физический fallback выставляет их на диске.
	if err := bt.ApplyDiffs(workDir, order, applyPatch, say); err != nil {
		return err
	}
	if pin != nil {
		pin(patchTimes)
	} else {
		for rel, created := range patchTimes {
			if err := bt.SetFileCreationTime(filepath.Join(workDir, filepath.FromSlash(rel)), created); err != nil {
				return fmt.Errorf("setting creation time for %s: %w", rel, err)
			}
		}
	}
	if err := bt.RunTools(r, workDir, order, bt.PhaseGenerate, say); err != nil {
		return err
	}
	say(3, "build: %s", prof.Build.Command)
	if err := r.Shell(prof.Build.Command, workDir); err != nil {
		return err
	}
	dst, err := bt.ProduceArtifact(workDir, distDir, prof.Build.Result, info, embedDistinfo, say)
	if err != nil {
		return err
	}
	say(3, "completed: %s, distinfo injected", dst)
	return nil
}

// diffCreationTimes calculates the creation time that each diff result must expose.
// The later of the diff package time and the current source file creation time wins.
func diffCreationTimes(workDir string, order []*bt.Package) (map[string]time.Time, error) {
	times := make(map[string]time.Time)
	for _, pkg := range order {
		for _, entry := range pkg.Entries {
			name := strings.ReplaceAll(entry.Name, "\\", "/")
			ext := filepath.Ext(name)
			if !strings.HasPrefix(name, "diff/") || (ext != ".diff" && ext != ".patch") {
				continue
			}

			rel := strings.TrimSuffix(strings.TrimPrefix(name, "diff/"), ext)
			key := filepath.ToSlash(filepath.Join(pkg.ID, "source", filepath.FromSlash(rel)))
			target := filepath.Join(workDir, filepath.FromSlash(key))

			var sourceCreated time.Time
			info, err := os.Stat(target)
			switch {
			case err == nil:
				sourceCreated = bt.FileCreationTime(info)
			case errors.Is(err, fs.ErrNotExist):
				// Diff creates a new file.
			default:
				return nil, fmt.Errorf("%s: stat diff source %s: %w", pkg.ID, rel, err)
			}

			created := pkg.Timestamp
			if sourceCreated.After(created) {
				created = sourceCreated
			}
			if previous := times[key]; previous.After(created) {
				created = previous
			}
			if !created.IsZero() {
				times[key] = created
			}
		}
	}
	return times, nil
}

func packageIDs(pkgs []*bt.Package) []string {
	ids := make([]string, 0, len(pkgs))
	for _, p := range pkgs {
		ids = append(ids, p.ID)
	}
	return ids
}
