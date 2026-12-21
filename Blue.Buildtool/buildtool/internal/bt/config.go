package bt

import (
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
		return nil, fmt.Errorf("конфигурация: %w", err)
	}
	for name, v := range map[string]string{"core": c.Core, "plugins": c.Plugins, "build": c.Build, "dist": c.Dist} {
		if v == "" {
			return nil, fmt.Errorf("конфигурация: не задан %s", name)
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
		return Profile{}, fmt.Errorf("профиль %q не найден в command", name)
	}
	if p.Build.Command == "" {
		return Profile{}, fmt.Errorf("профиль %s: не задан build.command", name)
	}
	if p.Build.Result == "" || !filepath.IsLocal(p.Build.Result) {
		return Profile{}, fmt.Errorf("профиль %s: build.result должен быть путём внутри каталога build", name)
	}
	if p.Run.Command == "" {
		return Profile{}, fmt.Errorf("профиль %s: не задан run.command", name)
	}
	return p, nil
}

// LoadConfig берёт конфигурацию из файла path, если он задан. Иначе — из встроенной
// (embedded возвращает nil, если её нет), затем из config.json в текущем каталоге.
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
		return nil, "", fmt.Errorf("встроенная конфигурация: %w", err)
	}
	if data != nil {
		c, err := ParseConfig(data)
		return c, "встроенная конфигурация", err
	}

	data, err = os.ReadFile(ConfigFileName)
	if err != nil {
		return nil, "", fmt.Errorf("нет встроенной конфигурации и не найден %s: %w", ConfigFileName, err)
	}
	c, err := ParseConfig(data)
	return c, ConfigFileName, err
}
