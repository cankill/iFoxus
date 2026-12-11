package bot

import (
	"bytes"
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
		for _, item := range []struct {
			name   string
			period types.ActivityPeriod
			shift  int
		}{
			{"activity-empty", types.ActivityHourly, 0}, {"activity-presence", types.ActivityHourly, 1}, {"activity-exact", types.ActivityHourly, 2}, {"activity-buckets", types.ActivityHourly, 26}, {"activity-day", types.ActivityDaily, 0}, {"activity-week", types.ActivityWeekly, 0},
		} {
			resp := s.GetActivity(item.period, item.shift)
			resp.OlderShift, resp.HasOlder, resp.NewerShift, resp.HasNewer = s.ActivityNavigation(item.period, item.shift)
			msg := renderNoActivity(resp)
			if seconds, _ := activityMetrics(activityBuckets(resp)); seconds > 0 || len(resp.Presence) > 0 {
				msg = renderActivityPhoto(bytes.NewReader(nil), resp)
			}
			data, err := json.MarshalIndent(msg, "", "  ")
			if err != nil {
				t.Fatal(err)
			}
			if err = os.WriteFile(filepath.Join(os.Getenv("IFOCUS_GOLDEN"), item.name+".json"), append(data, '\n'), 0600); err != nil {
				t.Fatal(err)
			}
		}

		for _, item := range []struct {
			name   string
			period types.ActivityPeriod
			shift  int
		}{
			{"presence-day", types.ActivityDaily, 0},
			{"presence-week", types.ActivityWeekly, 0},
			{"presence-empty", types.ActivityDaily, 1},
		} {
			resp := s.GetPresence(item.period, item.shift)
			resp.OlderShift, resp.HasOlder = s.NearestPresenceShift(item.period, item.shift, true)
			resp.NewerShift, resp.HasNewer = s.NearestPresenceShift(item.period, item.shift, false)
			data, err := json.MarshalIndent(renderPresenceReport(resp), "", "  ")
			if err != nil {
				t.Fatal(err)
			}
			if err := os.WriteFile(filepath.Join(os.Getenv("IFOCUS_GOLDEN"), item.name+".json"), append(data, '\n'), 0600); err != nil {
				t.Fatal(err)
			}
		}

	})
}
