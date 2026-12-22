// Команда buildtool собирает проект из .pq-пакетов по конфигурации (см. README).
//
// Порядок работы:
//  1. читает конфигурацию: встроенную (selfdata), иначе config.json;
//  2. запускает check_env (и setup_env при необходимости);
//  3. находит core и plugins, читает манифесты и строит distinfo;
//  4. сравнивает distinfo с вшитым в результат сборки: при совпадении сразу run;
//  5. иначе: пишет файлы пакетов в build, применяет prepare-инструменты,
//     diff и generate-инструменты, запускает build, копирует результат в dist
//     и вшивает distinfo;
//  6. запускает run.
package main

import (
	"flag"
	"fmt"
	"io"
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
	cfgPath := flag.String("config", "", "файл конфигурации вместо встроенной (по умолчанию: встроенная, затем config.json)")
	profileName := flag.String("profile", bt.DefaultProfile, "профиль из command")
	force := flag.Bool("force", false, "пересобрать, даже если distinfo совпадает")
	noRun := flag.Bool("no-run", false, "только собрать, без запуска run")
	logLvl := flag.Int("log-lvl", 0, "Logging lvl")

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

	say := func(lvl int, format string, args ...any) {
		if lvl <= *logLvl {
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
	if err := os.WriteFile(filepath.Join(distDir, "distinfo"), info, 0o644); err != nil {
		return err
	}
	say(4, "procedure for application: %s", strings.Join(packageIDs(order), " -> "))

	// Шаги 3–4: сравнение с вшитым distinfo результата.
	artifact := filepath.Join(distDir, filepath.Base(prof.Build.Result))
	if *force || !embeddedEquals(artifact, info) {
		say(0, "distinfo does not match the result, or the result is missing; building...")
		if err := build(r, prof, buildDir, distDir, pkgs, order, info, say); err != nil {
			return err
		}
	} else {
		say(3, "distinfo matches %s, no build needed", artifact)
	}

	if *noRun {
		return nil
	}
	r.Env = append(r.Env, "BT_ARTIFACT="+artifact)
	say(3, "launch: %s", prof.Run.Command)
	return r.Interactive(prof.Run.Command, distDir)
}

// build — шаг 5: запись пакетов, инструменты и diff, сборка и копирование результата.
func build(r *bt.Runner, prof bt.Profile, buildDir, distDir string, pkgs, order []*bt.Package, info []byte, say bt.Printer) error {
	if err := bt.WritePackages(buildDir, pkgs, say); err != nil {
		return err
	}
	if err := bt.RunTools(r, buildDir, order, bt.PhasePrepare, say); err != nil {
		return err
	}
	if err := bt.ApplyDiffs(buildDir, order, applyPatch, say); err != nil {
		return err
	}
	if err := bt.RunTools(r, buildDir, order, bt.PhaseGenerate, say); err != nil {
		return err
	}
	say(3, "build: %s", prof.Build.Command)
	if err := r.Shell(prof.Build.Command, buildDir); err != nil {
		return err
	}
	dst, err := bt.ProduceArtifact(buildDir, distDir, prof.Build.Result, info, embedDistinfo, say)
	if err != nil {
		return err
	}
	say(3, "completed: %s, distinfo injected", dst)
	return nil
}

func packageIDs(pkgs []*bt.Package) []string {
	ids := make([]string, 0, len(pkgs))
	for _, p := range pkgs {
		ids = append(ids, p.ID)
	}
	return ids
}
