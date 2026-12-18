package main

import (
	"encoding/json"
	"errors"
	"io"
	"mime"
	"net/http"
	"os"
	"path/filepath"
	"regexp"
	"slices"
	"strings"
	"sync"
	"unicode/utf8"
)

// Preferences live on the box under the authenticated account. Only display
// routing is specific to a target. Never use a mutable host name as identity.
type controlPreferences map[string]json.RawMessage

var preferenceLock sync.Mutex
var errPreferencesTooLarge = errors.New("preferences exceed LightOS response limit")

func preferenceFile(user string) string {
	return filepath.Join(storageDirectory(), "controls", hostID(user, "controls")+".json")
}

func readPreferences(user string) (controlPreferences, error) {
	prefs := make(controlPreferences)
	data, err := os.ReadFile(preferenceFile(user))
	if errors.Is(err, os.ErrNotExist) {
		return prefs, nil
	}
	if err != nil {
		return nil, err
	}
	if err := json.Unmarshal(data, &prefs); err != nil {
		return nil, err
	}
	return prefs, nil
}

func savePreferences(user string, patch controlPreferences) (controlPreferences, error) {
	preferenceLock.Lock()
	defer preferenceLock.Unlock()
	prefs, err := readPreferences(user)
	if err != nil {
		return nil, err
	}
	for key, val := range patch {
		prefs[key] = val
	}
	data, err := json.Marshal(prefs)
	if err != nil {
		return nil, err
	}
	// The LightOS preference proxy forwards up to 64 KiB, including any newline.
	if len(data) >= 64<<10 {
		return nil, errPreferencesTooLarge
	}
	path := preferenceFile(user)
	if err = os.MkdirAll(filepath.Dir(path), 0700); err != nil {
		return nil, err
	}
	if err = os.WriteFile(path+".tmp", data, 0600); err != nil {
		return nil, err
	}
	if err = os.Rename(path+".tmp", path); err != nil {
		return nil, err
	}
	return prefs, nil
}

var preferenceOptions = map[string][]string{
	"language":        {"zh", "en", "system"},
	"theme":           {"light", "dark", "system"},
	"lightbook":       {"off", "on"},
	"trackpad-type":   {"mac", "win"},
	"mac-cursor":      {"always", "system"},
	"screen-control":  {"trackpad", "touchscreen"},
	"video-codec":     {"auto", "h265", "h264", "jpeg"},
	"encoder-backend": {"auto", "vaapi", "nvenc", "qsv", "amf", "videotoolbox"},
	"stream-strategy": {"auto", "low_latency", "smooth", "quality_first"},
	"remote-input":    {"off", "on"},
	"shortcut-bar":    {"tabs", "keys"},
}

var shortcutKey = regexp.MustCompile(`^[A-Za-z][A-Za-z0-9]{0,31}$`)
var modifierKeys = []string{"ControlLeft", "AltLeft", "ShiftLeft", "MetaLeft"}

type shortcut struct {
	Label     string   `json:"label"`
	Key       string   `json:"key"`
	Modifiers []string `json:"modifiers"`
	Modifier  bool     `json:"modifier"`
	Text      string   `json:"text"`
}

func validPreference(key string, value json.RawMessage) bool {
	if targetPreference.MatchString(key) {
		var choice string
		if json.Unmarshal(value, &choice) != nil {
			return false
		}
		if strings.HasPrefix(key, "desktop-source-") {
			return choice == "physical" || choice == "virtual"
		}
		return choice == "on" || choice == "off"
	}
	if choices, ok := preferenceOptions[key]; ok {
		var s string
		return json.Unmarshal(value, &s) == nil && slices.Contains(choices, s)
	}
	dec := json.NewDecoder(strings.NewReader(string(value)))
	dec.DisallowUnknownFields()
	switch key {
	case "touch":
		var touch struct {
			Pointer, Scroll                float64
			Natural, Inertia, Tap, Haptics bool
		}
		return dec.Decode(&touch) == nil && touch.Pointer >= .4 && touch.Pointer <= 2 && touch.Scroll >= .4 && touch.Scroll <= 2
	case "toolbar-position":
		var pos struct {
			Edge  string
			Ratio float64
		}
		return dec.Decode(&pos) == nil && slices.Contains([]string{"left", "right", "top", "bottom"}, pos.Edge) && pos.Ratio >= 0 && pos.Ratio <= 1
	case "shortcuts":
		var keys []shortcut
		if dec.Decode(&keys) != nil || len(keys) == 0 || len(keys) > 64 {
			return false
		}
		for _, k := range keys {
			if strings.TrimSpace(k.Label) == "" || utf8.RuneCountInString(k.Label) > 40 || len(k.Modifiers) > 4 {
				return false
			}
			if k.Text != "" {
				if k.Key != "" || k.Modifier || len(k.Modifiers) > 0 || utf8.RuneCountInString(k.Text) != 1 {
					return false
				}
				continue
			}
			if !shortcutKey.MatchString(k.Key) || k.Modifier != slices.Contains(modifierKeys, k.Key) || k.Modifier && len(k.Modifiers) > 0 {
				return false
			}
			for i, m := range k.Modifiers {
				if !slices.Contains(modifierKeys, m) || slices.Contains(k.Modifiers[:i], m) {
					return false
				}
			}
		}
		return true
	}
	return false
}

var targetPreference = regexp.MustCompile(`^(desktop-source|display-standby)-([a-f0-9]{32}|instance-[a-zA-Z0-9_-]{1,256})$`)

func preferences(w http.ResponseWriter, r *http.Request) {
	user := owner(r)
	if user == "" {
		writeFailure(w, 401, "login_required")
		return
	}
	if site := r.Header.Get("Sec-Fetch-Site"); site != "" && site != "same-origin" {
		writeFailure(w, 403, "invalid_origin")
		return
	}
	var prefs controlPreferences
	var err error
	switch r.Method {
	case http.MethodGet:
		prefs, err = readPreferences(user)
	case http.MethodPatch:
		t, _, _ := mime.ParseMediaType(r.Header.Get("Content-Type"))
		if t != "application/json" {
			writeFailure(w, 415, "json_required")
			return
		}
		var patch controlPreferences
		dec := json.NewDecoder(http.MaxBytesReader(w, r.Body, 32<<10))
		if dec.Decode(&patch) != nil || len(patch) == 0 || dec.Decode(new(any)) != io.EOF {
			writeFailure(w, 400, "invalid_preferences")
			return
		}
		for name, value := range patch {
			if !validPreference(name, value) {
				writeFailure(w, 400, "invalid_preference")
				return
			}
		}
		prefs, err = savePreferences(user, patch)
		if errors.Is(err, errPreferencesTooLarge) {
			writeFailure(w, http.StatusRequestEntityTooLarge, "preferences_too_large")
			return
		}
	default:
		w.WriteHeader(http.StatusMethodNotAllowed)
		return
	}
	if err != nil {
		writeFailure(w, 500, "preferences_unavailable")
		return
	}
	writeJSON(w, 200, prefs)
}
