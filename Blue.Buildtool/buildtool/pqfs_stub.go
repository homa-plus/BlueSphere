//go:build !cgo && !windows

package main

import (
	"fmt"
	"runtime"
	"time"

	"buildtool/internal/bt"
)

// Platforms without a cgofuse build use the legacy package extraction path.
type pqFS struct{}

func (p *pqFS) pin(map[string]time.Time) {}

type mountedPQFS struct {
	filesystem *pqFS
	mountpoint string
}

func mountPQFS(buildDir string, pkgs []*bt.Package, times map[string]time.Time) (*mountedPQFS, error) {
	return nil, fmt.Errorf("cgofuse is unavailable with CGO disabled on %s", runtime.GOOS)
}

func (m *mountedPQFS) pin(times map[string]time.Time) {}

func (m *mountedPQFS) Close() error {
	return nil
}
