package bt

import "testing"

// Конфигурация в том виде, в котором она записана в спецификации (без лишней скобки в command).
const specConfig = `{
	core: "server-%version%.pq" //путь к главному файлу
	plugins: "plugins" //директория с плагинами
	build: "build"
	dist: "dist"
	logbuild: "dist/build.log"

	command: {
		common: {
			check_env: {
				command: "ckeck command", result: "result"
			},
			setup_env: {
				command: "setup command", result: "result"
			},
			build: {
				command: "build command", result: "result"
			},
			run: {
				command: "run command", result: "result"
			}
		}
	}
}`

func TestParseSpecConfig(t *testing.T) {
	c, err := ParseConfig([]byte(specConfig))
	if err != nil {
		t.Fatalf("ParseConfig: %v", err)
	}
	if c.Core != "server-%version%.pq" || c.Plugins != "plugins" || c.Build != "build" || c.Dist != "dist" {
		t.Fatalf("неверные пути: %+v", c)
	}
	if c.LogBuild != "dist/build.log" {
		t.Fatalf("logbuild = %q", c.LogBuild)
	}
	p, err := c.SelectProfile("common")
	if err != nil {
		t.Fatalf("SelectProfile: %v", err)
	}
	if p.CheckEnv.Command != "ckeck command" || p.CheckEnv.Result != "result" {
		t.Fatalf("check_env = %+v", p.CheckEnv)
	}
	if p.Run.Command != "run command" {
		t.Fatalf("run = %+v", p.Run)
	}
}

func TestLenientKeepsSlashesInStrings(t *testing.T) {
	var v struct {
		URL  string `json:"url"`
		Note string `json:"note"`
	}
	src := "{\n url: \"http://example.com/a//b\"\n note: value /* комментарий */\n}"
	if err := ParseLenient([]byte(src), &v); err != nil {
		t.Fatalf("ParseLenient: %v", err)
	}
	if v.URL != "http://example.com/a//b" || v.Note != "value" {
		t.Fatalf("получено %+v", v)
	}
}

func TestLenientManifestWithNotesAndTrailingComma(t *testing.T) {
	src := `{
  "id": "example-plugin",
  "name": "Example Plugin",
  "version": "1.2.0",
  "priority": 100,
  "dependencies": [
    {
      "id": "network-plugin",
      "version": "^2.0.0"
    }
  ],
  "tools": [
    {
      "name": "prepare",
      "path": "tools/prepare.py",
      "phase": "prepare",
      "apply": "self" (варианты self, core, plugins, all)
      "args": [
        "--file", "{file_name}"
      ]
    },
  ]
}`
	m, err := ParseManifest([]byte(src))
	if err != nil {
		t.Fatalf("ParseManifest: %v", err)
	}
	if m.ID != "example-plugin" || m.Priority != 100 || m.Version != "1.2.0" {
		t.Fatalf("манифест: %+v", m)
	}
	if len(m.Dependencies) != 1 || m.Dependencies[0].Version != "^2.0.0" {
		t.Fatalf("зависимости: %+v", m.Dependencies)
	}
	if len(m.Tools) != 1 || m.Tools[0].Apply != ApplySelf || len(m.Tools[0].Args) != 2 {
		t.Fatalf("инструменты: %+v", m.Tools)
	}
}

func TestLenientRejectsUnclosedString(t *testing.T) {
	var v map[string]any
	if err := ParseLenient([]byte(`{ a: "не закрыта }`), &v); err == nil {
		t.Fatal("ожидалась ошибка для незакрытой строки")
	}
}

func TestManifestValidation(t *testing.T) {
	cases := map[string]string{
		"bad id":      `{"id": "a/b", "version": "1.0.0"}`,
		"bad version": `{"id": "a", "version": "x"}`,
		"self dep":    `{"id": "a", "version": "1.0.0", "dependencies": [{"id": "a", "version": "*"}]}`,
		"bad phase":   `{"id": "a", "version": "1.0.0", "tools": [{"name": "t", "path": "tools/t.py", "phase": "patch"}]}`,
		"bad apply":   `{"id": "a", "version": "1.0.0", "tools": [{"name": "t", "path": "tools/t.py", "phase": "prepare", "apply": "some"}]}`,
		"escaping":    `{"id": "a", "version": "1.0.0", "tools": [{"name": "t", "path": "../x.py", "phase": "prepare"}]}`,
	}
	for name, src := range cases {
		if _, err := ParseManifest([]byte(src)); err == nil {
			t.Errorf("%s: ожидалась ошибка", name)
		}
	}
}
