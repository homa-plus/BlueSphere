package bt

import (
	"bytes"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"os"
	"os/exec"
	"path/filepath"
	"runtime"
	"sort"
	"time"
)

// outputWaitDelay — сколько ждать закрытия пайпов вывода после выхода команды.
const outputWaitDelay = 100 * time.Millisecond

// Printer печатает сообщение о ходе сборки.
type Printer func(lvl int, format string, args ...any)

// Runner запускает внешние команды. Stdout и Stderr получают вывод
// (обычно консоль вместе с логом сборки), Env — окружение процессов.
type Runner struct {
	Stdout io.Writer
	Stderr io.Writer
	Env    []string
}

func shellArgs(cmdline string) []string {
	if runtime.GOOS == "windows" {
		return []string{"cmd", "/C", cmdline}
	}
	return []string{"/bin/sh", "-c", cmdline}
}

func (r *Runner) exec(argv []string, dir string, stdout, stderr io.Writer) error {
	cmd := exec.Command(argv[0], argv[1:]...)
	cmd.Dir = dir
	cmd.Env = r.Env
	cmd.Stdout = stdout
	cmd.Stderr = stderr
	// Фоновые процессы (mspdbsrv, vctip, sccache) наследуют пайпы вывода и живут
	// после команды: без WaitDelay Run ждал бы и их.
	cmd.WaitDelay = outputWaitDelay
	err := cmd.Run()
	// ErrWaitDelay возвращается, только если сама команда завершилась успешно.
	if errors.Is(err, exec.ErrWaitDelay) {
		fmt.Fprintf(stderr, "buildtool: a background process still holds the output of %q; continuing\n", argv[len(argv)-1])
		return nil
	}
	return err
}

// Shell выполняет команду через оболочку и пишет её вывод в Stdout и Stderr.
func (r *Runner) Shell(cmdline, dir string) error {
	if err := r.exec(shellArgs(cmdline), dir, r.Stdout, r.Stderr); err != nil {
		return fmt.Errorf("Command %q: %w", cmdline, err)
	}
	return nil
}

// Capture выполняет команду через оболочку и возвращает её stdout.
// Вывод одновременно попадает в Stdout, чтобы его было видно.
func (r *Runner) Capture(cmdline, dir string) (string, error) {
	var buf bytes.Buffer
	err := r.exec(shellArgs(cmdline), dir, io.MultiWriter(&buf, r.Stdout), r.Stderr)
	return buf.String(), err
}

// Interactive запускает команду с вводом и выводом терминала (для run).
func (r *Runner) Interactive(cmdline, dir string) error {
	argv := shellArgs(cmdline)
	cmd := exec.Command(argv[0], argv[1:]...)
	cmd.Dir = dir
	cmd.Env = r.Env
	cmd.Stdin = os.Stdin
	cmd.Stdout = os.Stdout
	cmd.Stderr = os.Stderr
	if err := cmd.Run(); err != nil {
		return fmt.Errorf("run %q: %w", cmdline, err)
	}
	return nil
}

// listFiles возвращает обычные файлы каталога root рекурсивно, по возрастанию пути.
// Отсутствующий каталог даёт пустой список.
func listFiles(root string) ([]string, error) {
	var files []string
	err := filepath.WalkDir(root, func(p string, d fs.DirEntry, err error) error {
		if err != nil {
			return err
		}
		if d.Type().IsRegular() {
			files = append(files, p)
		}
		return nil
	})
	if errors.Is(err, fs.ErrNotExist) {
		return nil, nil
	}
	sort.Strings(files)
	return files, err
}

// copyFile копирует файл вместе с правами доступа.
func copyFile(src, dst string) error {
	in, err := os.Open(src)
	if err != nil {
		return err
	}
	defer in.Close()

	st, err := in.Stat()
	if err != nil {
		return err
	}
	if err := os.MkdirAll(filepath.Dir(dst), 0o755); err != nil {
		return err
	}
	out, err := os.OpenFile(dst, os.O_CREATE|os.O_WRONLY|os.O_TRUNC, st.Mode().Perm())
	if err != nil {
		return err
	}
	if _, err := io.Copy(out, in); err != nil {
		out.Close()
		return err
	}
	return out.Close()
}
