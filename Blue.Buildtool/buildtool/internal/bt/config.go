package bt

import (
	"errors"
	"fmt"
	"os"
	"path/filepath"
)

// DefaultProfile — профиль, который выбирается, если не задан -profile.
const DefaultProfile = "common"

// ConfigFileName — файл конфигурации, если в бинарнике нет встроенной.
const ConfigFileName = "config.json"

// Step — команда и ожидаемый результат. Смысл result зависит от шага:
// для check_env — подстрока, которая должна быть в выводе команды;
// для build — путь к файлу-результату относительно каталога build;
// для setup_env и run — не используется.
type Step struct {
	Command string `json:"command"`
	Result  string `json:"result"`
}

// Profile — набор команд одного профиля.
type Profile struct {
	CheckEnv Step `json:"check_env"`
	SetupEnv Step `json:"setup_env"`
	Build    Step `json:"build"`
	Run      Step `json:"run"`
}

// Config — конфигурация сборки.
type Config struct {
	Core     string             `json:"core"`
	Plugins  string             `json:"plugins"`
	Build    string             `json:"build"`
	Dist     string             `json:"dist"`
	LogBuild string             `json:"logbuild"`
	Command  map[string]Profile `json:"command"`
}

// ParseConfig разбирает конфигурацию и проверяет обязательные поля.
func ParseConfig(data []byte) (*Config, error) {
	var c Config
	if err := ParseLenient(data, &c); err != nil {
		return nil, fmt.Errorf("configuration: %w", err)
	}
	for name, v := range map[string]string{"core": c.Core, "plugins": c.Plugins, "build": c.Build, "dist": c.Dist} {
		if v == "" {
			return nil, fmt.Errorf("configuration: %s is not set", name)
		}
	}
	if c.LogBuild == "" {
		c.LogBuild = filepath.Join(c.Dist, "build.log")
	}
	return &c, nil
}

// SelectProfile возвращает профиль и проверяет, что нужные команды заданы.
func (c *Config) SelectProfile(name string) (Profile, error) {
	p, ok := c.Command[name]
	if !ok {
		return Profile{}, fmt.Errorf("profile %q was not found in command", name)
	}
	if p.Build.Command == "" {
		return Profile{}, fmt.Errorf("profile %s: build.command is not set", name)
	}
	if p.Build.Result == "" || !filepath.IsLocal(p.Build.Result) {
		return Profile{}, fmt.Errorf("profile %s: build.result must be a path inside the build directory", name)
	}
	if p.Run.Command == "" {
		return Profile{}, fmt.Errorf("profile %s: run.command is not set", name)
	}
	return p, nil
}

// LoadConfig берёт конфигурацию из файла path, если он задан. Иначе — из встроенной
// (embedded возвращает nil, если её нет), затем из config.json рядом с исполняемым файлом
// и, для режима разработки, из текущего каталога.
// Возвращает конфигурацию и строку с описанием источника.
func LoadConfig(path string, embedded func() ([]byte, error)) (*Config, string, error) {
	if path != "" {
		data, err := os.ReadFile(path)
		if err != nil {
			return nil, "", err
		}
		c, err := ParseConfig(data)
		return c, path, err
	}

	data, err := embedded()
	if err != nil {
		return nil, "", fmt.Errorf("embedded configuration: %w", err)
	}
	if data != nil {
		c, err := ParseConfig(data)
		return c, "embedded configuration", err
	}

	// Prefer the config next to the executable so launchers can be started from
	// any working directory. Keep a working-directory fallback for "go run".
	if executable, execErr := os.Executable(); execErr == nil {
		executableConfig := filepath.Join(filepath.Dir(executable), ConfigFileName)
		data, readErr := os.ReadFile(executableConfig)
		if readErr == nil {
			c, parseErr := ParseConfig(data)
			return c, executableConfig, parseErr
		}
		if !errors.Is(readErr, os.ErrNotExist) {
			return nil, "", fmt.Errorf("reading %s: %w", executableConfig, readErr)
		}
	}

	data, err = os.ReadFile(ConfigFileName)
	if err != nil {
		return nil, "", fmt.Errorf("no embedded configuration and %s was not found: %w", ConfigFileName, err)
	}
	absoluteConfig, absErr := filepath.Abs(ConfigFileName)
	if absErr != nil {
		return nil, "", absErr
	}
	c, err := ParseConfig(data)
	return c, absoluteConfig, err
}
