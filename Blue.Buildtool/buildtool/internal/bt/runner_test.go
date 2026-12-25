//go:build !windows

package bt

import (
	"bytes"
	"strings"
	"testing"
	"time"
)

// Фоновый процесс, переживший команду (как mspdbsrv или vctip после cargo),
// держит пайп вывода и не должен подвешивать buildtool.
func TestShellDoesNotWaitForLingeringChild(t *testing.T) {
	var out, errOut bytes.Buffer
	r := &Runner{Stdout: &out, Stderr: &errOut}
	start := time.Now()
	if err := r.Shell("sleep 30 & echo done", t.TempDir()); err != nil {
		t.Fatal(err)
	}
	if d := time.Since(start); d > 15*time.Second {
		t.Fatalf("Shell waited for the background process: %v", d)
	}
	if !strings.Contains(out.String(), "done") {
		t.Fatalf("output lost: %q", out.String())
	}
}

func TestShellKeepsFailureWithLingeringChild(t *testing.T) {
	var out, errOut bytes.Buffer
	r := &Runner{Stdout: &out, Stderr: &errOut}
	if err := r.Shell("sleep 30 & exit 3", t.TempDir()); err == nil {
		t.Fatal("expected an error")
	}
}
