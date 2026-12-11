package bot

import (
	"encoding/json"
	"os"
	"parental-control/internal/lib/types"
	"parental-control/internal/statistics/statstorage"
	"path/filepath"
	"testing"
	"testing/synctest"
	"time"
)

func TestExportIFocus(t *testing.T) {
	synctest.Test(t, func(t *testing.T) {
		time.Sleep(time.Date(2026, 11, 12, 14, 20, 0, 0, time.Local).Sub(time.Now()))
		s := statstorage.Open()
		for _, tc := range []struct {
			name  string
			shift int
		}{{"empty", 0}, {"hour", 2}, {"older", 26}, {"day", 0}, {"week", 0}, {"sites", 2}} {
			var a, d *types.AppInfoResponse
			switch tc.name {
			case "day":
				a = s.GetStatisticsDay(tc.shift)
				d = s.GetDomainStatisticsDay(tc.shift)
				a.OlderShift, a.HasOlder = s.NearestDayShift(tc.shift, true)
				d.OlderShift, d.HasOlder = s.NearestDomainDayShift(tc.shift, true)
			case "week":
				a = s.GetStatisticsWeek(tc.shift)
				d = s.GetDomainStatisticsWeek(tc.shift)
				a.OlderShift, a.HasOlder = s.NearestWeekShift(tc.shift, true)
				d.OlderShift, d.HasOlder = s.NearestDomainWeekShift(tc.shift, true)
			default:
				a = s.GetStatisticsShifted(tc.shift)
				d = s.GetDomainStatistics(tc.shift)
				a.OlderShift, a.HasOlder = s.NearestShift(tc.shift, true)
				a.NewerShift, a.HasNewer = s.NearestShift(tc.shift, false)
				d.OlderShift, d.HasOlder = s.NearestDomainShift(tc.shift, true)
				d.NewerShift, d.HasNewer = s.NearestDomainShift(tc.shift, false)
			}
			m := renderHourlyRich(a, d)
			switch tc.name {
			case "day":
				m = renderDailyWithSites(a, d)
			case "week":
				m = renderWeeklyWithSites(a, d)
			case "sites":
				m = renderSites(d)
			}
			data, e := json.MarshalIndent(m, "", "  ")
			if e != nil {
				t.Fatal(e)
			}
			if e = os.WriteFile(filepath.Join(os.Getenv("IFOCUS_GOLDEN"), tc.name+".json"), append(data, '\n'), 0600); e != nil {
				t.Fatal(e)
			}
		}
	})
}
