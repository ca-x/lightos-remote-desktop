package main

import (
	"context"
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"
	"time"
)

func TestRuntimeControlPrioritizesPackageCommandsOverPowerReads(t *testing.T) {
	// Stop an admitted command at persistence, before it could contact any
	// device. A rejected command must never get as far as the package gate.
	blockedDir := filepath.Join(t.TempDir(), "file-not-directory")
	if err := os.WriteFile(blockedDir, nil, 0600); err != nil {
		t.Fatal(err)
	}
	t.Setenv("REMOTE_DESKTOP_STATE_DIR", blockedDir)

	for _, tc := range []struct {
		action, powerAction, wantError string
		approvalPending, wantCancel    bool
		wantStatus                     int
	}{
		{"update", "read", "desktop_preference_save_failed", false, true, 500},
		{"update-confirmed", "read", "desktop_preference_save_failed", false, true, 500},
		{"install", "read", "desktop_preference_save_failed", false, true, 500},
		{"update", "enable", "power_busy", false, false, 409},
		{"update-confirmed", "restore", "power_busy", false, false, 409},
		{"uninstall", "wol-probe", "power_busy", false, false, 409},
		{"update", "read", "windows_approval_pending", true, false, 409},
	} {
		t.Run(tc.action+"/"+tc.powerAction+"/"+tc.wantError, func(t *testing.T) {
			const id = "test-host"
			ctx, cancel := context.WithCancel(context.Background())
			defer cancel()
			job := &powerJob{action: tc.powerAction, cancel: cancel}
			record := hostRecord{
				owner: "test-user", until: time.Now().Add(time.Minute), manifestDevice: "test-device",
				registration: hostRegistration{Platform: "win32", DeviceID: "test-device", BoxID: "test-box", ControlService: "test-control",
					Agent: map[string]any{"target": "win32-x64", "controller_protocol": float64(2), "installed": true,
						"permissions": map[string]any{"requesting": tc.approvalPending}},
				},
			}
			registry := hostRegistry{hosts: map[string]hostRecord{id: record}, powerJobs: map[string]*powerJob{id: job}}
			req := httptest.NewRequest(http.MethodPost, "/api/hosts/"+id+"/"+tc.action, strings.NewReader("{}"))
			req.SetPathValue("id", id)
			req.SetPathValue("action", tc.action)
			req.Header.Set("Content-Type", "application/json")
			req.Header.Set("X-HC-User-ID", record.owner)
			res := httptest.NewRecorder()
			registry.control(res, req)

			var body struct{ Error string }
			if err := json.Unmarshal(res.Body.Bytes(), &body); err != nil {
				t.Fatal(err)
			}
			if res.Code != tc.wantStatus || body.Error != tc.wantError {
				t.Fatalf("control() = %d %q, want %d %q", res.Code, body.Error, tc.wantStatus, tc.wantError)
			}
			wantJob := job
			if tc.wantCancel {
				wantJob = nil
			}
			if (ctx.Err() != nil) != tc.wantCancel || registry.powerJobs[id] != wantJob {
				t.Fatalf("power job cancellation = %v, want %t; retained job = %v", ctx.Err(), tc.wantCancel, registry.powerJobs[id] != nil)
			}
			if registry.hosts[id].packageCommand {
				t.Fatal("failed action left the device's package gate held")
			}
		})
	}
}
