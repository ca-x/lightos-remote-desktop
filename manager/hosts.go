package main

import (
	"context"
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"
	"strings"
	"sync"
	"time"

	sdk "gitee.com/linakesi/lzc-sdk/lang/go"
	"gitee.com/linakesi/lzc-sdk/lang/go/common"
	"github.com/ponzS/lightos-remote-desktop/manager/tunnel"
	"google.golang.org/grpc/metadata"
)

type hostRegistration struct {
	ID              string         `json:"id"`
	Name            string         `json:"name"`
	Platform        string         `json:"platform"`
	DeviceID        string         `json:"device_id"`
	Service         string         `json:"terminal_service_name"`
	DesktopService  string         `json:"desktop_service_name"`
	ControlService  string         `json:"control_service_name"`
	ControlPassword string         `json:"control_password"`
	Agent           map[string]any `json:"agent,omitempty"`
	Epoch           string         `json:"terminal_epoch"`
	Secret          string         `json:"terminal_secret"`
	BoxID           string         `json:"box_id"`
	Desktop         struct {
		Enabled         bool   `json:"enabled"`
		Ready           bool   `json:"ready"`
		Port            int    `json:"port"`
		Password        string `json:"password"`
		Epoch           string `json:"epoch"`
		RequiresConsent bool   `json:"requires_consent"`
	} `json:"desktop"`
}
type hostRecord struct {
	registration   hostRegistration
	owner          string
	until          time.Time
	source         *desktopSource
	sourceURL      string
	stop           *desktopStop
	accessDisabled bool
	starting       bool
	sessions       *desktopSessions
	packageCommand bool
	removal        bool
	manifestDevice string
	readyEpoch     string
}
type hostRegistry struct {
	powerJobs            map[string]*powerJob
	permissionPrompts    map[string]time.Time
	windowsDesktopSetups map[string]*windowsDesktopSetup
	windowsLockJobs      map[string]*windowsLockJob
	consent              map[string]*consentBinding
	mu                   sync.Mutex
	hosts                map[string]hostRecord
	persisted            []byte
}

func newHostRegistry() *hostRegistry {
	h := &hostRegistry{hosts: make(map[string]hostRecord), consent: make(map[string]*consentBinding)}
	h.restore()
	h.restoreConsent()
	return h
}
func hostID(owner, id string) string {
	sum := sha256.Sum256([]byte(owner + "\x00" + id))
	return hex.EncodeToString(sum[:16])
}

// Local network suffixes belong to discovery, not the card or window title.
// Keep the registered name intact for storage and device operations.
func (r hostRegistration) displayName() string {
	name := strings.TrimSuffix(strings.TrimSpace(r.Name), ".")
	if i := strings.LastIndexByte(name, '.'); i > 0 {
		suffix := name[i+1:]
		if strings.EqualFold(suffix, "lan") || strings.EqualFold(suffix, "local") {
			if short := strings.TrimSpace(name[:i]); short != "" {
				return short
			}
		}
	}
	return r.Name
}

func (r hostRecord) isCurrentDevice(device string) bool {
	return device != "" && (device == r.registration.DeviceID || device == r.manifestDevice)
}

func (h *hostRegistry) list(owner, currentDevice string) []desktopTarget {
	h.mu.Lock()
	defer h.mu.Unlock()
	targets := make([]desktopTarget, 0)
	for id, record := range h.hosts {
		if record.source != nil {
			continue
		}
		if record.owner != owner {
			continue
		}
		r := record.registration
		online := record.until.After(time.Now())
		permissions, _ := r.Agent["permissions"].(map[string]any)
		state, _ := r.Agent["status"].(string)
		if !online {
			state = "offline"
		} else if record.stop != nil {
			state = record.stopStatus()
		} else if r.Desktop.Enabled {
			reason := permissions["reason_code"]
			if reason == "lock_screen_ready" || reason == "session_locked" && !r.Desktop.Ready {
				state = "locked"
			} else if !r.Desktop.Ready && record.readyEpoch != "" && (state == "" || state == "starting" || state == "running") {
				state = "temporarily_unavailable"
			}
		}
		target := desktopTarget{agent: r.Agent, Kind: "device", ID: id, Name: r.displayName(), Platform: r.Platform, URL: "/desktop/" + id + "/", RequiresConsent: r.Desktop.RequiresConsent,
			DeviceID:       r.DeviceID,
			CurrentDevice:  record.isCurrentDevice(currentDevice),
			PowerSupported: powerVerifier(record) != "",
			CanLaunch:      online && record.canLaunch() && !record.isCurrentDevice(currentDevice),
			CanUninstall:   record.manifestDevice != "", Removing: record.removal,
			AccessEnabled: record.accessEnabled(), Managed: r.ControlService != "", Online: online, Enabled: r.Desktop.Enabled, Ready: online && record.desktopReady(), Status: state, Permissions: permissions}
		if binding := h.consent[id]; binding.allows(record) && len(binding.streams) != 0 {
			target.WindowsConsent = true
			target.Ready = true
			target.CanLaunch = !target.CurrentDevice
		}
		target.WindowsLock = h.windowsLockJobs[id].snapshot(record, time.Now())
		if stamp := previewStamp(id); stamp != "" {
			target.Preview = "/api/previews/" + id + "?v=" + stamp
		}
		targets = append(targets, target)
	}
	return targets
}

func ownedDevice(ctx context.Context, uid, id string) (*sdk.APIGateway, *common.EndDevice, error) {
	api, err := sdk.NewAPIGateway(ctx)
	if err != nil {
		return nil, nil, err
	}
	ctx = metadata.NewOutgoingContext(ctx, metadata.Pairs("X-Hc-User-Id", uid, "X_LZCAPI_UID", uid))
	devices, err := api.Devices.ListEndDevices(ctx, &common.ListEndDeviceRequest{Uid: uid})
	if err == nil {
		for _, d := range devices.GetDevices() {
			// ShellCoreInfo.id is the client's network peer ID. Resolve it only
			// within this user's verified devices, then store the platform ID.
			matches := d.GetUniqueDeivceId() == id || d.GetAvoidUseThisPeerId() == id
			if matches && d.GetUniqueDeivceId() != "" && d.GetIsOnline() && strings.HasPrefix(d.GetDeviceApiUrl(), "https://") {
				return api, d, nil
			}
		}
	}
	api.Close()
	return nil, nil, errors.New("device is not online or not owned by this account")
}

func (record hostRecord) sameWindowsRuntime(previous hostRecord) bool {
	current := record.registration.Agent
	prior := previous.registration.Agent
	hash, _ := current["binary_sha256"].(string)
	return record.sameDevice(previous) && current["target"] == "win32-x64" && prior["target"] == "win32-x64" &&
		hash != "" && prior["binary_sha256"] == hash && record.registration.ControlService == previous.registration.ControlService &&
		record.registration.ControlPassword == previous.registration.ControlPassword && powerVerifier(record) == powerVerifier(previous)
}

// The PC periodically replaces its entire permission report. Keep the last
// completed request visible across read-only probes for this same installation.
func keepWindowsLockResult(record, previous hostRecord) {
	if !record.sameWindowsRuntime(previous) || !previous.until.After(time.Now()) {
		return
	}
	p, _ := record.registration.Agent["permissions"].(map[string]any)
	if !needsWindowsLockSetup(p) {
		return
	}
	if p["requesting"] == true || (p["lock_screen_console_required"] == false && p["lock_screen_request_result"] == "console_required") {
		delete(p, "lock_screen_request_result")
		return
	}
	if p["lock_screen_request_result"] == nil {
		last, _ := previous.registration.Agent["permissions"].(map[string]any)
		result, _ := last["lock_screen_request_result"].(string)
		switch result {
		case "console_required":
			// Older reports omit this flag. Only an explicit probe from
			// the PC can clear the requirement for local confirmation.
			if p["lock_screen_console_required"] != false {
				p["lock_screen_request_result"] = result
			}
		case "install_failed", "service_not_ready", "failed", "declined", "unlock_required", "submitted",
			"session_changed", "prompt_failed", "dispatch_failed", "timed_out":
			p["lock_screen_request_result"] = result
		}
	}
}

func (h *hostRegistry) register(w http.ResponseWriter, r *http.Request) {
	if r.Method != http.MethodPost {
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	if !strings.HasPrefix(r.Header.Get("Content-Type"), "application/json") || r.Header.Get("Sec-Fetch-Site") == "cross-site" {
		writeFailure(w, http.StatusForbidden, "invalid_registration_origin")
		return
	}
	var registration hostRegistration
	decoder := json.NewDecoder(http.MaxBytesReader(w, r.Body, 8192))
	if decoder.Decode(&registration) != nil || registration.ID == "" || len(registration.ID) > 128 {
		writeFailure(w, 400, "invalid_registration")
		return
	}
	id := hostID(owner(r), registration.ID)
	if registration.ControlService == "" && (!registration.Desktop.Enabled || !registration.Desktop.Ready) {
		h.mu.Lock()
		// Late cleanup from a previous runtime must not withdraw its replacement.
		if current, ok := h.hosts[id]; ok && (registration.DesktopService == "" || current.registration.DesktopService == registration.DesktopService) {
			current.until = time.Time{}
			current.registration.Desktop.Ready = false
			current.registration.Desktop.Password = ""
			current.registration.DesktopService = ""
			current.registration.Secret = ""
			current.readyEpoch = ""
			h.hosts[id] = current
			h.persist()
		}
		h.mu.Unlock()
		w.WriteHeader(204)
		return
	}
	d := registration.Desktop
	managed := registration.ControlService != ""
	if managed && (!strings.HasPrefix(registration.ControlService, "cloud.lazycat.remote-desktop.control."+registration.ID+".") || strings.ContainsAny(registration.ControlService, "/\\\r\n?#") || len(registration.ControlService) > 256 || len(registration.ControlPassword) < 32 || len(registration.ControlPassword) > 256) {
		writeFailure(w, 400, "invalid_control_registration")
		return
	}
	direct := registration.DesktopService != ""
	if managed && d.Ready && !direct {
		writeFailure(w, 400, "missing_desktop_service")
		return
	}
	if direct {
		if registration.DesktopService != "cloud.lazycat.remote-desktop.managed."+registration.ID+"."+d.Epoch || d.Epoch == "" || strings.ContainsAny(registration.DesktopService, "/\\\r\n?#") {
			writeFailure(w, 400, "invalid_registration")
			return
		}
	} else if !managed && (registration.Service != "cloud.lazycat.lightos.client-terminal.managed."+registration.ID+"."+registration.Epoch || d.Epoch != registration.Epoch || len(registration.Secret) < 32 || len(registration.Secret) > 256) {
		writeFailure(w, 400, "invalid_registration")
		return
	}
	if len(registration.Name) > 256 || (d.Ready && (d.Port < 1 || d.Port > 65535 || len(d.Password) < 32 || len(d.Password) > 256 || !d.Enabled)) {
		writeFailure(w, 400, "invalid_registration")
		return
	}
	values := []string{registration.DeviceID, registration.BoxID}
	if d.Ready {
		values = append(values, d.Epoch, d.Password)
	}
	if !direct && !managed {
		values = append(values, registration.Epoch, registration.Secret, registration.Service)
	}
	for _, value := range values {
		if value == "" || strings.ContainsAny(value, "\r\n") {
			writeFailure(w, 400, "invalid_registration")
			return
		}
	}
	ctx, cancel := context.WithTimeout(r.Context(), 6*time.Second)
	defer cancel()
	api, device, err := ownedDevice(ctx, owner(r), registration.DeviceID)
	if err != nil {
		writeFailure(w, 403, "device_unavailable")
		return
	}
	api.Close()
	registration.DeviceID = device.GetUniqueDeivceId()
	// The controller sends the same device header on registration and on its
	// manifest request. Only accept identifiers resolved by the platform.
	manifestDevice := currentDeviceID(r)
	if manifestDevice != registration.DeviceID && manifestDevice != device.GetAvoidUseThisPeerId() {
		manifestDevice = ""
	}
	h.mu.Lock()
	record := hostRecord{registration: registration, manifestDevice: manifestDevice, owner: owner(r), until: time.Now().Add(35 * time.Second)}
	var epoch string
	if d.Enabled && d.Epoch != "" {
		sum := sha256.Sum256([]byte(d.Epoch))
		epoch = hex.EncodeToString(sum[:])
		if d.Ready {
			record.readyEpoch = epoch
		}
	}
	// The unchanged PC controller uses the permission process to wake this
	// worker. Keep power approval independent of desktop access and readiness.
	if job := h.powerJobs[id]; job != nil && job.controlService == registration.ControlService && job.verifier == powerVerifier(record) {
		permissions, _ := registration.Agent["permissions"].(map[string]any)
		permissions["requesting"] = false
	}
	previous, exists := h.hosts[id]
	if exists && previous.until.After(time.Now()) {
		prior, _ := previous.registration.Agent["controller_protocol"].(float64)
		incoming, _ := registration.Agent["controller_protocol"].(float64)
		if prior >= 2 && incoming < 2 {
			h.mu.Unlock()
			w.WriteHeader(http.StatusNoContent)
			return
		}
	}
	// Never let a replacement Windows controller or runtime redeem a
	// one-use confirmation requested for the previous installation.
	if exists && previous.registration.Agent["target"] == "win32-x64" && time.Now().Before(h.permissionPrompts[id]) &&
		(!previous.until.After(time.Now()) || !record.sameWindowsRuntime(previous)) {
		// A zero deadline cancels the prompt. Only a worker claim removes it.
		h.permissionPrompts[id] = time.Time{}
	}
	if exists && record.sameDevice(previous) {
		keepWindowsLockResult(record, previous)
		record.accessDisabled = previous.accessDisabled
		record.sessions = previous.sessions
		record.removal = previous.removal
		if record.isRemoved() && !record.switchingRuntime() {
			// Leave failed cleanup retryable even if promotion already succeeded.
			deployment, _ := registration.Agent["deployment"].(map[string]any)
			if deployment["stage"] == "completed" {
				record.removal = false
			}
		}
		record.packageCommand = previous.packageCommand
		record.stop = previous.stop
		record.starting = previous.starting
		// A failed health check cannot start a runtime that has already been
		// ready. A replacement runtime reports a new desktop epoch.
		if previous.readyEpoch == epoch {
			record.readyEpoch = epoch
		}
		if record.stop != nil {
			if registration.ControlService != previous.registration.ControlService {
				record.stop.retryAt = time.Time{}
			}
			if registration.ControlService != previous.registration.ControlService || d.Enabled {
				record.stop.confirmedService = ""
			}
			if !d.Enabled && !record.stop.running && (previous.registration.ControlService == "offline" || record.stop.confirmedService == registration.ControlService) {
				record.stop = nil
			}
		}
	}
	if managed {
		// An old controller may restore its local start intent after a restart.
		// Only a launch tracked by this manager should keep a managed host up.
		if d.Enabled && record.sessions == nil && !record.starting && record.stop == nil {
			record.stop = &desktopStop{}
		}
	}
	if binding := h.consent[id]; binding != nil {
		if !binding.allows(record) || previous.registration.ControlService != registration.ControlService {
			binding.closeStreams()
		}
		if record.isRemoved() && binding.matches(record) {
			delete(h.consent, id)
			if err := h.saveConsent(); err != nil {
				h.consent[id] = binding
			}
		}
	}
	h.hosts[id] = record
	h.persist()
	h.observeWindowsLock(id, record)
	h.scheduleDesktopStop(id, record)
	h.mu.Unlock()
	w.WriteHeader(http.StatusNoContent)
}

func (h *hostRegistry) proxy(w http.ResponseWriter, r *http.Request, catalog *runtimeCatalog) {
	if origin := r.Header.Get("Origin"); origin != "" && origin != "https://"+r.Host && origin != "http://"+r.Host {
		writeFailure(w, http.StatusForbidden, "invalid_desktop_origin")
		return
	}
	id, path, found := strings.Cut(strings.TrimPrefix(r.URL.Path, "/desktop/"), "/")
	if !found {
		http.NotFound(w, r)
		return
	}
	h.mu.Lock()
	record, ok := h.hosts[id]
	canLaunch := ok && record.canLaunch()
	h.mu.Unlock()
	if !ok || record.owner != owner(r) || !record.until.After(time.Now()) {
		writeFailure(w, 403, "desktop_unavailable")
		return
	}
	viewerInput := path == "viewer-input"
	if viewerInput && (currentDeviceID(r) == "" || currentDeviceID(r) != record.registration.DeviceID) {
		writeFailure(w, http.StatusForbidden, "viewer_identity_required")
		return
	}
	if !viewerInput && record.isCurrentDevice(currentDeviceID(r)) {
		http.Error(w, "请从另一台设备连接此远程桌面。 / Connect to this desktop from another device.", http.StatusForbidden)
		return
	}
	if h.proxyConsent(w, r, id, path, record) {
		return
	}
	// An actual same-origin navigation can use the bundled page. Never
	// launch from a prefetch, cross-site link, or consent-pending request.
	localVersion := ""
	if (path == "" || path == "index.html") && r.Method == http.MethodGet && canLaunch && record.registration.ControlService != "" &&
		!record.registration.Desktop.RequiresConsent && r.Header.Get("Sec-Fetch-Site") == "same-origin" &&
		r.Header.Get("Sec-Fetch-Mode") == "navigate" && strings.Contains(r.Header.Get("Accept"), "text/html") &&
		r.Header.Get("Purpose") == "" && r.Header.Get("Sec-Purpose") == "" {
		localVersion = catalog.viewerVersion(record.registration.Agent)
	}
	if !record.desktopReady() && localVersion == "" {
		if (path == "" || path == "index.html") && r.Method == http.MethodGet && canLaunch {
			openURL := "/open.html?id=" + id
			if r.URL.Query().Get("from") == "lightos" {
				openURL += "&from=lightos"
			}
			http.Redirect(w, r, openURL, http.StatusSeeOther)
		} else {
			writeFailure(w, http.StatusConflict, "desktop_unavailable")
		}
		return
	}
	ctx, cancel := context.WithTimeout(r.Context(), 6*time.Second)
	api, device, err := ownedDevice(ctx, owner(r), record.registration.DeviceID)
	if err != nil {
		cancel()
		writeFailure(w, 503, "device_unavailable")
		return
	}
	defer api.Close()
	if localVersion != "" {
		cancel()
		writeManagedPage(w, record, localVersion)
		return
	}
	deviceProxy, err := api.NewDeviceProxy(device.GetDeviceApiUrl())
	if err != nil {
		cancel()
		writeFailure(w, 503, "device_unavailable")
		return
	}
	token, err := deviceProxy.GetAuthToken(ctx)
	deviceProxy.Close()
	cancel()
	if err != nil {
		writeFailure(w, 503, "device_authorization_failed")
		return
	}
	host := record.registration
	transport := &http.Transport{ResponseHeaderTimeout: 15 * time.Second}
	upstream := &url.URL{Scheme: "http", Host: "physical-desktop", Path: "/"}
	if host.DesktopService != "" {
		upstream, err = url.Parse(device.GetDeviceApiUrl())
		if err != nil || upstream.Scheme != "https" || upstream.Host == "" || upstream.User != nil || upstream.RawQuery != "" || upstream.Fragment != "" {
			writeFailure(w, 503, "device_unavailable")
			return
		}
		upstream.Path = strings.TrimRight(upstream.Path, "/") + "/s/" + host.DesktopService + "/"
	} else {
		target := tunnel.Target{InstanceID: host.ID, AccountID: record.owner, BoxID: host.BoxID, DeviceID: host.DeviceID, Epoch: host.Epoch, Secret: host.Secret, Service: host.Service, DeviceURL: device.GetDeviceApiUrl(), DeviceToken: token.Token}
		transport.DialContext = func(ctx context.Context, _, _ string) (net.Conn, error) {
			return tunnel.Dial(ctx, target, "remote-desktop", "127.0.0.1", host.Desktop.Port)
		}
	}
	defer transport.CloseIdleConnections()
	trackStream := host.ControlService != "" && (path == "ws" || viewerInput)
	var closeStream context.CancelFunc
	if trackStream {
		var streamContext context.Context
		streamContext, closeStream = context.WithCancel(r.Context())
		defer closeStream()
		r = r.WithContext(streamContext)
	}
	var disconnected func()
	proxy := &httputil.ReverseProxy{
		Director: func(req *http.Request) {
			req.URL.Scheme = upstream.Scheme
			req.URL.Host = upstream.Host
			req.URL.Path = upstream.Path + path
			req.URL.RawPath = ""
			req.Host = r.Host
			for key := range req.Header {
				lower := strings.ToLower(key)
				if strings.HasPrefix(lower, "x-hc-") || lower == "cookie" || lower == "lzc-auth-token" || lower == "lzc-api-auth-token" {
					req.Header.Del(key)
				}
			}
			if host.DesktopService != "" {
				req.Host = upstream.Host
				if req.Header.Get("Origin") != "" {
					req.Header.Set("Origin", "https://"+upstream.Host)
				}
				query := req.URL.Query()
				query.Del("lzc_dapi_auth_token")
				req.URL.RawQuery = query.Encode()
				req.Header.Set("lzc_dapi_auth_token", token.Token)
			}
			req.SetBasicAuth("lightos", host.Desktop.Password)
			if path == "" || path == "index.html" {
				req.Header.Del("Accept-Encoding")
			}
			req.Header.Del("X-LightOS-Viewer-Input")
			if viewerInput {
				req.Header.Set("X-LightOS-Viewer-Input", "1")
			}
		}, Transport: transport, FlushInterval: -1,
		ModifyResponse: func(response *http.Response) error {
			if trackStream && response.StatusCode == http.StatusSwitchingProtocols {
				var err error
				disconnected, err = h.trackConnection(id, record, r, closeStream)
				return err
			}
			if path == "" || path == "index.html" {
				return decorateDesktopPage(response, record.owner, host.displayName(), false, host.ControlService != "")
			}
			return nil
		},
		ErrorHandler: func(w http.ResponseWriter, r *http.Request, _ error) {
			http.Error(w, "Remote desktop is unavailable", http.StatusBadGateway)
		},
	}
	defer func() {
		if disconnected != nil {
			disconnected()
		}
	}()
	proxy.ServeHTTP(w, r)
}
