package main

import (
	"strings"
	"testing"
)

func TestValidateHunks(t *testing.T) {
	tests := []struct {
		name    string
		patch   string
		wantErr string
	}{
		{
			name: "valid hunk",
			patch: "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n one\n-old\n+new\n",
		},
		{
			name: "wrong old count",
			patch: "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,3 +1,2 @@\n one\n-old\n+new\n",
			wantErr: "expected 3 old / 2 new lines, found 2 old / 2 new",
		},
		{
			name: "wrong new count",
			patch: "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,3 @@\n one\n-old\n+new\n",
			wantErr: "expected 2 old / 3 new lines, found 2 old / 2 new",
		},
		{
			name: "invalid header",
			patch: "@@ -1 +1,2 @@\n-old\n+new\n",
			wantErr: "invalid hunk header",
		},
		{
			name: "no newline marker",
			patch: "@@ -1 +1 @@\n-old\n+new\n\\ No newline at end of file\n",
		},
	}
	for _, tt := range tests {
		t.Run(tt.name, func(t *testing.T) {
			err := validateHunks([]byte(tt.patch))
			if tt.wantErr == "" {
				if err != nil {
					t.Fatalf("unexpected error: %v", err)
				}
				return
			}
			if err == nil || !strings.Contains(err.Error(), tt.wantErr) {
				t.Fatalf("got %v, want error containing %q", err, tt.wantErr)
			}
		})
	}
}
