package presence

import (
	"encoding/json"
	"os"
	"path/filepath"
	"testing"
	"time"
)

// Exercise the Go controller, including reopening its database before each operation.
func TestIFocusSchedule(t *testing.T) {
	start := time.Date(2026, 9, 7, 16, 30, 15, 0, time.Local)
	path := filepath.Join(t.TempDir(), "presence-settings.json")
	var cases []map[string]any
	for _, step := range []struct {
		action   string
		argument string
		elapsed  time.Duration
	}{
		{"status", "", 0}, {"on", "22:00-06:00 Fri,Mon,Mon", 0}, {"status", "", 10 * time.Hour},
		{"on", "Wed,Sat", 0}, {"off", "", 0}, {"on", "", 0}, {"on", "15:00", 0},
		{"on", "18:45", 0}, {"on", "1D10h20m30S", 0}, {"on", "30s", 0},
		{"status", "", 29 * time.Second}, {"status", "", 30 * time.Second}, {"on", "Fri", 31 * time.Second},
		{"on", "00:00-00:00", 31 * time.Second}, {"on", "0s", 0}, {"on", "2s1h", 0},
		{"on", "1m 2h", 0}, {"on", "Mon Fri", 0}, {"on", "99999999999999d", 0},
	} {
		at := start.Add(step.elapsed)
		controller, err := OpenController(path, OptionsFromValues(false, 60, 120, 3, 8, 18, []int{1, 2, 3, 4, 5}))
		if err != nil {
			t.Fatal(err)
		}
		var snap Snapshot
		switch step.action {
		case "on":
			snap, err = controller.Enable(step.argument, at)
		case "off":
			snap, err = controller.Disable(at)
		default:
			snap = controller.Snapshot(at)
		}
		c := map[string]any{"action": step.action, "arg": step.argument, "seconds": int(step.elapsed.Seconds())}
		if err != nil {
			c["error"] = err.Error()
		} else {
			policy := snap.Policy
			c["active"] = snap.ActiveNow
			c["enabled"] = policy.Enabled
			c["mode"] = string(policy.Mode)
			if !policy.Until.IsZero() {
				c["until"] = policy.Until.Format("2006-01-02 15:04:05")
			}
			c["start"] = policy.StartMinute
			c["end"] = policy.EndMinute
			c["days"] = policy.WorkDays
		}
		cases = append(cases, c)
	}
	data, err := json.MarshalIndent(cases, "", "  ")
	if err != nil {
		t.Fatal(err)
	}
	if err = os.WriteFile(os.Getenv("IFOCUS_SCHEDULE_REFERENCE"), append(data, '\n'), 0600); err != nil {
		t.Fatal(err)
	}
}
