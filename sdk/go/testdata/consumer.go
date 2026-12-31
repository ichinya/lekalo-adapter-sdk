package main

import (
	"fmt"
	"strings"

	sdk "github.com/ichinya/lekalo-adapter-sdk-go/runtime"
)

func main() {
	if sdk.IsPlanID("plan-") || !sdk.IsPlanID("plan-"+strings.Repeat("a", 64)) {
		panic("plan ID grammar")
	}
	fmt.Println("go-consumer-ok")
}
