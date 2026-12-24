package main

import (
	"context"
	"crypto/rand"
	"encoding/hex"
	"encoding/json"
	"io"
	"net/http"
	"time"
)

// A Windows installation may complete after the management page closes.
// Only an explicit install/update on the same device can prepare its lock
// access. Routine recovery never opens or asks Windows to approve anything.
type windowsDesktopSetup struct {
	host  hostRecord
	until time.Time
}

type windowsLockJob struct {
	host             hostRecord
	id, kind, result string
	until            time.Time
	claimed          bool
}

type windowsLockStatus struct {
	Kind   string `json:"kind"`
	Phase  string `json:"phase"`
	Result string `json:"result,omitempty"`
}

const windowsLockDelivery = 12 * time.Second
const windowsLockWait = 125 * time.Second

// All lifecycle state is accessed with the registry locked.
func (job *windowsLockJob) snapshot(record hostRecord, now time.Time) *windowsLockStatus {
	if job == nil || !record.sameWindowsRuntime(job.host) {
		return nil
	}
	result := job.result
	if result == "" && !now.Before(job.until) {
		result = "not_delivered"
		if job.claimed {
			result = "result_unavailable"
		}
	}
	if result != "" {
		return &windowsLockStatus{Kind: job.kind, Phase: "done", Result: result}
	}
	phase := "sending"
	if job.claimed {
		phase = "waiting"
	}
	return &windowsLockStatus{Kind: job.kind, Phase: phase}
}

func (h *hostRegistry) windowsLockPending(id string, record hostRecord) bool {
	state := h.windowsLockJobs[id].snapshot(record, time.Now())
	if state != nil && state.Phase != "done" {
		return true
	}
	// Older runtimes do not report a scoped transaction. Let their current
	// worker return before an automatic stop would kill its permission process.
	permissions, _ := record.registration.Agent["permissions"].(map[string]any)
	return record.registration.Agent["target"] == "win32-x64" && record.until.After(time.Now()) && permissions["requesting"] == true
}

func (h *hostRegistry) observeWindowsLock(id string, record hostRecord) {
	if record.registration.Agent["target"] != "win32-x64" || record.removal || record.packageCommand || record.switchingRuntime() {
		return
	}
	p, _ := record.registration.Agent["permissions"].(map[string]any)
	if p["windows_lock_lifecycle"] != true || powerVerifier(record) == "" || p["requesting"] == true {
		return
	}
	now := time.Now()
	state := h.windowsLockJobs[id].snapshot(record, now)
	if state != nil && state.Phase != "done" {
		return
	}
	if state != nil && state.Kind == "recover" && p["lock_screen_status"] == "running" {
		delete(h.windowsLockJobs, id)
		state = nil
	}
	kind := ""
	if setup := h.windowsDesktopSetups[id]; setup != nil {
		if !now.Before(setup.until) || !record.sameDevice(setup.host) || record.registration.ControlService != setup.host.registration.ControlService {
			delete(h.windowsDesktopSetups, id)
		} else if installedNewWindowsRuntime(record, setup.host) && p["lock_screen_console_required"] == false && p["can_start"] == true {
			// Consume the install intent even if the existing component needs
			// no action. Polling must never reissue a cancelled system dialog.
			delete(h.windowsDesktopSetups, id)
			if needsWindowsLockSetup(p) {
				kind = "configure"
			}
		}
	}
	// A finished installation is not a recovery attempt. The first stop
	// after a successful setup must still trigger unattended startup.
	if kind == "" && (state == nil || state.Kind != "recover") && p["lock_screen_authorized"] == true && p["lock_screen_status"] == "stopped" {
		kind = "recover"
	}
	if kind == "" || h.powerJobs[id] != nil || (record.stop != nil && record.stop.running) {
		return
	}
	var nonce [32]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		return
	}
	if h.windowsLockJobs == nil {
		h.windowsLockJobs = make(map[string]*windowsLockJob)
	}
	job := &windowsLockJob{host: record, id: hex.EncodeToString(nonce[:]), kind: kind, until: now.Add(windowsLockDelivery)}
	h.windowsLockJobs[id] = job
	go h.deliverWindowsLockJob(id, job)
}

func installedNewWindowsRuntime(record, previous hostRecord) bool {
	hash, _ := record.registration.Agent["binary_sha256"].(string)
	return len(hash) == 64 && hash != previous.registration.Agent["binary_sha256"] &&
		runtimeInstalled(record.registration.Agent, record.registration.Desktop.Ready)
}

func (h *hostRegistry) deliverWindowsLockJob(id string, job *windowsLockJob) {
	ctx, cancel := context.WithTimeout(context.Background(), windowsLockDelivery)
	defer cancel()
	for ctx.Err() == nil {
		h.mu.Lock()
		current := h.hosts[id]
		state := job.snapshot(current, time.Now())
		pending := h.windowsLockJobs[id] == job && current.until.After(time.Now()) && state != nil && state.Phase == "sending"
		h.mu.Unlock()
		if !pending {
			return
		}
		_, _ = forwardHostControl(ctx, current, "permissions")
		select {
		case <-ctx.Done():
			return
		case <-time.After(time.Second):
		}
	}
}

// The caller verified the same Windows device and the runtime's worker key.
func (h *hostRegistry) windowsLockWorker(w http.ResponseWriter, r *http.Request, id string, record hostRecord, verified bool) bool {
	job := h.windowsLockJobs[id]
	state := job.snapshot(record, time.Now())
	switch r.PathValue("phase") {
	case "claim":
		if !verified || state == nil || state.Phase != "sending" || record.removal || record.packageCommand || record.switchingRuntime() {
			return false
		}
		job.claimed = true
		job.until = time.Now().Add(windowsLockWait)
		writeJSON(w, http.StatusOK, map[string]string{"action": "windows-lock-" + job.kind, "nonce": job.id})
		return true
	case "windows-lock-result":
		var body struct {
			Nonce  string `json:"nonce"`
			Result string `json:"result"`
		}
		if !verified || state == nil || state.Phase != "waiting" || json.NewDecoder(io.LimitReader(r.Body, 512)).Decode(&body) != nil || body.Nonce != job.id || !validWindowsLockResult(body.Result) {
			writeFailure(w, http.StatusConflict, "expired_lock_request")
			return true
		}
		job.result = body.Result
		w.WriteHeader(http.StatusNoContent)
		return true
	}
	return false
}

func validWindowsLockResult(result string) bool {
	switch result {
	case "authorized", "no_action", "install_failed", "service_not_ready", "failed", "declined", "unlock_required", "submitted",
		"session_changed", "prompt_failed", "dispatch_failed", "timed_out", "console_required":
		return true
	}
	return false
}
