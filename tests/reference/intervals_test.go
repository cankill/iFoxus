package statstorage

import (
	"parental-control/internal/lib/types"
	"testing"
	"testing/synctest"
	"time"
)

// Replay the same application changes as the Rust session test.
func TestIFocusCounters(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		before := time.Unix(1800000000, 0).Add(-2 * time.Second)
		time.Sleep(time.Until(before))
		store := Open()
		store.increaseAppUsageTime(before.Format(TruncatedToHour), "test.Editor", 700)
		time.Sleep(5 * time.Second)
		start := store.IncreaseStatistics("test.Editor", before)
		time.Sleep(time.Second)
		start = store.IncreaseStatistics("test.Player", start)
		time.Sleep(6 * time.Second)
		store.IncreaseStatistics("com.apple.loginwindow", start)
		time.Sleep(12 * time.Second)
		store = Open()
		start = time.Now()
		time.Sleep(time.Second)
		store.IncreaseStatistics("test.Player", start)
	})
}

// Generate independent contextual-domain and presence buckets with the pinned writers.
func TestIFocusObservations(t *testing.T) {
	store := Open()
	start := time.Date(2026, 11, 12, 14, 0, 0, 0, time.Local)
	browser := "com.apple.Safari"
	for i, s := range []struct {
		domain        string
		raw, measured int64
	}{
		{"example.org", 2000, 2000}, {"other.test", 12000, 3000}, {"example.org", 3000, 3000},
	} {
		store.AddDomainSample(browser, types.DomainTick{At: start.Add(time.Duration(i) * time.Second), BrowserBundleID: browser, Domain: s.domain, RawMillis: s.raw, Millis: s.measured, ForegroundVerified: true})
	}
	for i, kind := range []types.PresenceKind{types.PresencePresent, types.PresenceUnavailable, types.PresenceMissing, types.PresenceMissing} {
		sample := types.PresenceSample{At: start.Add(time.Duration(i) * time.Minute), Kind: kind, Seconds: 60, MissThreshold: 2}
		store.AddPresenceSample(sample)
		store.AddPresenceSample(sample)
	}
}
