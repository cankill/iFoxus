// Build inside a temporary checkout of the pinned Go reference.
package main

import (
	"encoding/json"
	"fmt"
	"os"
	"parental-control/internal/lib/types"
	"parental-control/internal/statistics/statstorage"
	"sort"
	"time"
)

func rows(items types.AppInfos) [][2]any {
	sort.Slice(items, func(i, j int) bool {
		if items[i].Duration == items[j].Duration {
			return items[i].Identity < items[j].Identity
		}
		return items[i].Duration > items[j].Duration
	})
	result := make([][2]any, 0, len(items))
	for _, item := range items {
		if item.Duration > 0 {
			result = append(result, [2]any{item.Identity, item.Duration.Milliseconds()})
		}
	}
	return result
}

func main() {
	if len(os.Args) != 3 || os.Getenv("PARENTAL_CONTROL_DB") == "" {
		panic("usage: reference-day YYYY-MM-DD NEW_OUTPUT_FILE (set PARENTAL_CONTROL_DB)")
	}
	date, err := time.Parse("2006-01-02", os.Args[1])
	if err != nil {
		panic(err)
	}
	now := time.Now()
	today := time.Date(now.Year(), now.Month(), now.Day(), 0, 0, 0, 0, time.UTC)
	shift := int(today.Sub(date).Hours() / 24)
	if shift <= 0 {
		panic("choose a completed day")
	}
	db := statstorage.Open()
	apps, domains := db.GetStatisticsDay(shift), db.GetDomainStatisticsDay(shift)
	if apps.TimeStamp != os.Args[1] || domains.TimeStamp != os.Args[1] {
		panic("unexpected report date")
	}
	bytes, err := json.Marshal(map[string]any{"date": apps.TimeStamp, "application_millis": rows(apps.AppInfos), "domain_millis": rows(domains.AppInfos)})
	if err != nil {
		panic(err)
	}
	f, err := os.OpenFile(os.Args[2], os.O_WRONLY|os.O_CREATE|os.O_EXCL, 0600)
	if err != nil {
		panic(err)
	}
	if _, err = f.Write(append(bytes, '\n')); err != nil {
		panic(err)
	}
	if err = f.Close(); err != nil {
		panic(err)
	}
	fmt.Println("Go daily report saved.")
}
