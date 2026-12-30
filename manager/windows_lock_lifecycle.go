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

// The managed path restores only already-approved Windows lock access.
// Installing or updating the desktop never starts a Windows consent dialog.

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
	if binding := h.consent[id]; binding.matches(record) && binding.updatingUntil.After(time.Now()) {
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
	if (state != nil && state.Kind == "recover") || p["lock_screen_authorized"] != true || p["lock_screen_status"] != "stopped" ||
		h.powerJobs[id] != nil || (record.stop != nil && record.stop.running) {
		return
	}
	_ = h.startWindowsLockJob(id, record, "recover", now)
}

func (h *hostRegistry) startWindowsLockJob(id string, record hostRecord, kind string, now time.Time) bool {
	var nonce [32]byte
	if _, err := rand.Read(nonce[:]); err != nil {
		return false
	}
	if h.windowsLockJobs == nil {
		h.windowsLockJobs = make(map[string]*windowsLockJob)
	}
	job := &windowsLockJob{host: record, id: hex.EncodeToString(nonce[:]), kind: kind, until: now.Add(windowsLockDelivery)}
	h.windowsLockJobs[id] = job
	go h.deliverWindowsLockJob(id, job)
	return true
}

func (record hostRecord) ordinaryWindowsDesktop() bool {
	p, _ := record.registration.Agent["permissions"].(map[string]any)
	return record.registration.Platform == "win32" && p["can_start"] == true &&
		p["reason_code"] != "session_locked" && p["reason_code"] != "lock_screen_ready" && p["reason_code"] != "windows_protected_desktop"
}

// The worker still needs local approval; no background operation uses this route.
func (h *hostRegistry) windowsAccessAction(id string, record hostRecord) string {
	p, _ := record.registration.Agent["permissions"].(map[string]any)
	if !record.ordinaryWindowsDesktop() || !runtimeInstalled(record.registration.Agent, record.registration.Desktop.Ready) ||
		powerVerifier(record) == "" || p["windows_unified_access"] != true {
		return ""
	}
	binding := h.consent[id]
	if !binding.matches(record) {
		return "access"
	}
	if p["lock_screen_update_available"] == true {
		return "refresh"
	}
	// Optional driver preparation may have been declined or failed. The
	// desktop grant remains valid and must never be requested again for it.
	if !binding.EmbeddedVDD && p["windows_driver_setup"] == true {
		return "driver"
	}
	return ""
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
