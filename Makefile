.PHONY: build run dmg icon clean

build:
	cargo build --release

run:
	cargo run

icon:
	bash scripts/generate-icon.sh

dmg: icon
	bash scripts/create-dmg.sh

clean:
	cargo clean
	rm -rf build/
	rm -f assets/AppIcon.icns assets/icon_generated.png
	rm -rf assets/AppIcon.iconset
