package statstorage

import (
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
