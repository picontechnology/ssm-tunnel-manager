#!/bin/bash
# Generate a simple app icon using macOS built-in tools
# Creates an .icns file from a programmatically generated PNG

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_DIR="$(dirname "$SCRIPT_DIR")"
ICONSET_DIR="$PROJECT_DIR/assets/AppIcon.iconset"
ICNS_FILE="$PROJECT_DIR/assets/AppIcon.icns"

# Check for custom icon
if [ -f "$PROJECT_DIR/assets/icon.png" ]; then
    echo "Using custom icon from assets/icon.png"
    SOURCE_PNG="$PROJECT_DIR/assets/icon.png"
else
    echo "Generating default icon..."
    SOURCE_PNG="$PROJECT_DIR/assets/icon_generated.png"

    # Generate a simple icon using Python (available on macOS)
    python3 -c "
import struct, zlib

def create_png(width, height):
    def chunk(chunk_type, data):
        c = chunk_type + data
        crc = struct.pack('>I', zlib.crc32(c) & 0xffffffff)
        return struct.pack('>I', len(data)) + c + crc

    # IHDR
    ihdr = struct.pack('>IIBBBBB', width, height, 8, 6, 0, 0, 0)

    # Image data - gradient circle icon
    raw = b''
    cx, cy = width / 2, height / 2
    r = min(width, height) / 2 - 2
    for y in range(height):
        raw += b'\x00'  # filter none
        for x in range(width):
            dx, dy = x - cx, y - cy
            dist = (dx*dx + dy*dy) ** 0.5
            if dist <= r:
                # Blue-teal gradient
                t = (y / height)
                red = int(30 + 20 * t)
                green = int(120 + 80 * (1-t))
                blue = int(200 + 55 * (1-t))
                alpha = 255
                # Draw a tunnel/pipe shape
                inner_r = r * 0.35
                ring_r = r * 0.6
                if dist <= inner_r:
                    # Dark center (tunnel opening)
                    red, green, blue = 20, 40, 60
                elif dist <= ring_r:
                    # Ring highlight
                    t2 = (dist - inner_r) / (ring_r - inner_r)
                    red = int(50 + 150 * (1 - t2))
                    green = int(180 + 75 * (1 - t2))
                    blue = int(220 + 35 * (1 - t2))
                raw += struct.pack('BBBB', red, green, blue, alpha)
            else:
                raw += b'\x00\x00\x00\x00'

    idat = zlib.compress(raw)

    png = b'\x89PNG\r\n\x1a\n'
    png += chunk(b'IHDR', ihdr)
    png += chunk(b'IDAT', idat)
    png += chunk(b'IEND', b'')
    return png

with open('$SOURCE_PNG', 'wb') as f:
    f.write(create_png(1024, 1024))
print('Generated 1024x1024 icon')
"
fi

# Create iconset directory
rm -rf "$ICONSET_DIR"
mkdir -p "$ICONSET_DIR"

# Generate all required sizes
sizes=(16 32 64 128 256 512)
for size in "${sizes[@]}"; do
    sips -z "$size" "$size" "$SOURCE_PNG" --out "$ICONSET_DIR/icon_${size}x${size}.png" >/dev/null 2>&1
    double=$((size * 2))
    sips -z "$double" "$double" "$SOURCE_PNG" --out "$ICONSET_DIR/icon_${size}x${size}@2x.png" >/dev/null 2>&1
done

# iconutil requires specific naming
cd "$ICONSET_DIR"
mv icon_16x16.png icon_16x16.png 2>/dev/null || true
mv icon_32x32.png icon_32x32.png 2>/dev/null || true
mv icon_128x128.png icon_128x128.png 2>/dev/null || true
mv icon_256x256.png icon_256x256.png 2>/dev/null || true
mv icon_512x512.png icon_512x512.png 2>/dev/null || true

# Create icns
iconutil -c icns "$ICONSET_DIR" -o "$ICNS_FILE"
rm -rf "$ICONSET_DIR"

echo "Icon created: $ICNS_FILE"
