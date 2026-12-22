package bt

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
	"strings"
)

// EmbedFunc дописывает данные в конец файла (в результате сборки это distinfo).
type EmbedFunc func(path string, data []byte) error

// EnsureEnv выполняет check_env. Если проверка не прошла, запускает setup_env
// и проверяет снова.
func EnsureEnv(r *Runner, p Profile, dir string, say Printer) error {
	if strings.TrimSpace(p.CheckEnv.Command) == "" {
		say(4, "check_env не задан, пропускаю")
		return nil
	}
	if checkEnv(r, p.CheckEnv, dir) {
		say(4, "check_env: окружение в порядке")
		return nil
	}
	if strings.TrimSpace(p.SetupEnv.Command) == "" {
		return errors.New("check_env не пройден, а setup_env не задан")
	}
	say(3, "check_env не пройден, запускаю setup_env")
	if err := r.Shell(p.SetupEnv.Command, dir); err != nil {
		return fmt.Errorf("setup_env: %w", err)
	}
	if !checkEnv(r, p.CheckEnv, dir) {
		return errors.New("check_env не пройден даже после setup_env")
	}
	say(3, "check_env: окружение настроено")
	return nil
}

// checkEnv — успешный код выхода и, если задан result, подстрока result в выводе.
func checkEnv(r *Runner, s Step, dir string) bool {
	out, err := r.Capture(s.Command, dir)
	if err != nil {
		return false
	}
	if s.Result == "" {
		return true
	}
	return strings.Contains(out, s.Result)
}

// ProduceArtifact копирует результат сборки build.result в distDir и дописывает
// в копию distinfo. Возвращает путь к файлу в dist.
func ProduceArtifact(buildDir, distDir, result string, distinfo []byte, embed EmbedFunc, say Printer) (string, error) {
	src := filepath.Join(buildDir, filepath.FromSlash(result))
	st, err := os.Stat(src)
	if err != nil {
		return "", fmt.Errorf("результат сборки %s не найден: %w", result, err)
	}
	if !st.Mode().IsRegular() {
		return "", fmt.Errorf("результат сборки %s не является файлом", result)
	}

	dst := filepath.Join(distDir, filepath.Base(result))
	if err := copyFile(src, dst); err != nil {
		return "", fmt.Errorf("копирование результата: %w", err)
	}
	if err := embed(dst, distinfo); err != nil {
		return "", fmt.Errorf("встраивание distinfo: %w", err)
	}
	say(3, "result: %s", dst)
	return dst, nil
}
