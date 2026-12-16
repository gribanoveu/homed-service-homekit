// Minimal QR encoder for the HomeKit setup URI: version 1 (21x21), ECC level M,
// alphanumeric mode, exactly 20 characters (X-HM:// + 9 payload + 4 Setup ID).
// Exposes window.homedHomeKitQrSvg(text) returning an inline SVG string, or ''
// when the text does not fit this fixed QR version.
(function ()
{
    const ALPHANUMERIC = '0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:';
    const SIZE = 21;
    const DATA_CODEWORDS = 16;
    const ECC_CODEWORDS = 10;
    const EXPECTED_LENGTH = 20;

    const GF_EXP = new Uint8Array(512);
    const GF_LOG = new Uint8Array(256);
    (function ()
    {
        let x = 1;
        for (let i = 0; i < 255; i++)
        {
            GF_EXP[i] = x;
            GF_LOG[x] = i;
            x <<= 1;
            if (x & 0x100)
                x ^= 0x11d;
        }
        for (let i = 255; i < 512; i++)
            GF_EXP[i] = GF_EXP[i - 255];
    })();

    function gfMultiply(a, b)
    {
        return a === 0 || b === 0 ? 0 : GF_EXP[GF_LOG[a] + GF_LOG[b]];
    }

    function reedSolomon(data, eccLength)
    {
        let generator = [1];
        for (let i = 0; i < eccLength; i++)
        {
            const next = new Array(generator.length + 1).fill(0);
            for (let j = 0; j < generator.length; j++)
            {
                next[j] ^= generator[j];
                next[j + 1] ^= gfMultiply(generator[j], GF_EXP[i]);
            }
            generator = next;
        }

        const remainder = new Array(eccLength).fill(0);
        for (const byte of data)
        {
            const factor = byte ^ remainder[0];
            remainder.shift();
            remainder.push(0);
            if (factor !== 0)
            {
                for (let i = 0; i < eccLength; i++)
                    remainder[i] ^= gfMultiply(generator[i + 1], factor);
            }
        }
        return remainder;
    }

    function encodeData(text)
    {
        const bits = [];
        const push = (value, length) =>
        {
            for (let i = length - 1; i >= 0; i--)
                bits.push((value >>> i) & 1);
        };
        push(0b0010, 4);
        push(text.length, 9);
        for (let i = 0; i < text.length; i += 2)
        {
            const first = ALPHANUMERIC.indexOf(text[i]);
            if (i + 1 < text.length)
            {
                const second = ALPHANUMERIC.indexOf(text[i + 1]);
                push(first * 45 + second, 11);
            }
            else
            {
                push(first, 6);
            }
        }

        const capacity = DATA_CODEWORDS * 8;
        for (let i = 0; i < 4 && bits.length < capacity; i++)
            bits.push(0);
        while (bits.length % 8 !== 0)
            bits.push(0);

        const bytes = [];
        for (let i = 0; i < bits.length; i += 8)
        {
            let byte = 0;
            for (let j = 0; j < 8; j++)
                byte = (byte << 1) | bits[i + j];
            bytes.push(byte);
        }
        const pads = [0xEC, 0x11];
        for (let i = 0; bytes.length < DATA_CODEWORDS; i++)
            bytes.push(pads[i % 2]);
        return bytes;
    }

    function maskBit(mask, x, y)
    {
        switch (mask)
        {
            case 0: return (x + y) % 2 === 0;
            case 1: return y % 2 === 0;
            case 2: return x % 3 === 0;
            case 3: return (x + y) % 3 === 0;
            case 4: return (Math.floor(y / 2) + Math.floor(x / 3)) % 2 === 0;
            case 5: return ((x * y) % 2) + ((x * y) % 3) === 0;
            case 6: return (((x * y) % 2) + ((x * y) % 3)) % 2 === 0;
            default: return (((x + y) % 2) + ((x * y) % 3)) % 2 === 0;
        }
    }

    function buildMatrix(codewords)
    {
        const matrix = Array.from({ length: SIZE }, () => new Array(SIZE).fill(0));
        const reserved = Array.from({ length: SIZE }, () => new Array(SIZE).fill(false));

        const setFunction = (x, y, dark) =>
        {
            if (x < 0 || x >= SIZE || y < 0 || y >= SIZE)
                return;
            matrix[y][x] = dark ? 1 : 0;
            reserved[y][x] = true;
        };
        const reserve = (x, y) =>
        {
            if (x >= 0 && x < SIZE && y >= 0 && y < SIZE)
                reserved[y][x] = true;
        };
        const drawFinder = (cx, cy) =>
        {
            for (let dy = -4; dy <= 4; dy++)
            {
                for (let dx = -4; dx <= 4; dx++)
                {
                    const distance = Math.max(Math.abs(dx), Math.abs(dy));
                    setFunction(cx + dx, cy + dy, distance !== 2 && distance !== 4);
                }
            }
        };

        drawFinder(3, 3);
        drawFinder(SIZE - 4, 3);
        drawFinder(3, SIZE - 4);

        for (let i = 8; i < SIZE - 8; i++)
        {
            setFunction(i, 6, i % 2 === 0);
            setFunction(6, i, i % 2 === 0);
        }

        // Reserve format information cells and the dark module; drawFormat
        // writes the actual bits once the mask is chosen.
        for (let i = 0; i < 9; i++)
        {
            reserve(8, i);
            reserve(i, 8);
        }
        for (let i = 0; i < 8; i++)
        {
            reserve(SIZE - 1 - i, 8);
            reserve(8, SIZE - 1 - i);
        }

        const dataBits = [];
        for (const byte of codewords)
        {
            for (let i = 7; i >= 0; i--)
                dataBits.push((byte >>> i) & 1);
        }

        const pairs = [];
        for (let right = SIZE - 1; right >= 1; right -= 2)
        {
            if (right === 6)
                right = 5;
            pairs.push([right, right - 1]);
        }

        const place = (mask) =>
        {
            const out = matrix.map(row => row.slice());
            let bitIndex = 0;
            let upward = true;
            for (const [right, left] of pairs)
            {
                for (let i = 0; i < SIZE; i++)
                {
                    const y = upward ? SIZE - 1 - i : i;
                    for (const x of [right, left])
                    {
                        if (reserved[y][x])
                            continue;
                        const bit = dataBits[bitIndex++] ?? 0;
                        out[y][x] = bit ^ (maskBit(mask, x, y) ? 1 : 0);
                    }
                }
                upward = !upward;
            }
            return out;
        };

        return { place, reserveDataLength: dataBits.length };
    }

    function drawFormat(matrix, mask)
    {
        // ECC level M is 00 in the format bits, so data = mask.
        const data = mask;
        let remainder = data;
        for (let i = 0; i < 10; i++)
            remainder = (remainder << 1) ^ ((remainder >>> 9) * 0x537);
        const bits = ((data << 10) | remainder) ^ 0x5412;
        const bitAt = i => (bits >>> i) & 1;
        const set = (x, y, value) =>
        {
            if (x >= 0 && x < SIZE && y >= 0 && y < SIZE)
                matrix[y][x] = value ? 1 : 0;
        };

        for (let i = 0; i <= 5; i++)
            set(8, i, bitAt(i));
        set(8, 7, bitAt(6));
        set(8, 8, bitAt(7));
        set(7, 8, bitAt(8));
        for (let i = 9; i < 15; i++)
            set(14 - i, 8, bitAt(i));

        for (let i = 0; i < 8; i++)
            set(SIZE - 1 - i, 8, bitAt(i));
        for (let i = 8; i < 15; i++)
            set(8, SIZE - 15 + i, bitAt(i));
        set(8, SIZE - 8, 1);
    }

    function penaltyScore(matrix)
    {
        let penalty = 0;

        const linePenalty = line =>
        {
            let score = 0;
            let color = line[0];
            let run = 1;
            for (let i = 1; i < line.length; i++)
            {
                if (line[i] === color)
                {
                    run++;
                }
                else
                {
                    if (run >= 5)
                        score += 3 + (run - 5);
                    color = line[i];
                    run = 1;
                }
            }
            if (run >= 5)
                score += 3 + (run - 5);

            const text = line.map(value => value ? '1' : '0').join('');
            for (const pattern of ['00001011101', '10111010000'])
            {
                let from = 0;
                for (;;)
                {
                    const index = text.indexOf(pattern, from);
                    if (index < 0)
                        break;
                    score += 40;
                    from = index + 1;
                }
            }
            return score;
        };

        for (let y = 0; y < SIZE; y++)
            penalty += linePenalty(matrix[y]);
        for (let x = 0; x < SIZE; x++)
        {
            const column = [];
            for (let y = 0; y < SIZE; y++)
                column.push(matrix[y][x]);
            penalty += linePenalty(column);
        }

        for (let y = 0; y < SIZE - 1; y++)
        {
            for (let x = 0; x < SIZE - 1; x++)
            {
                const color = matrix[y][x];
                if (color === matrix[y][x + 1] && color === matrix[y + 1][x] && color === matrix[y + 1][x + 1])
                    penalty += 3;
            }
        }

        let dark = 0;
        for (const row of matrix)
        {
            for (const cell of row)
                dark += cell;
        }
        const percent = dark * 100 / (SIZE * SIZE);
        penalty += 10 * Math.floor(Math.abs(percent - 50) / 5);
        return penalty;
    }

    function qrSvg(text)
    {
        if (typeof text !== 'string' || text.length !== EXPECTED_LENGTH)
            return '';
        for (const character of text)
        {
            if (ALPHANUMERIC.indexOf(character) < 0)
                return '';
        }

        const data = encodeData(text);
        const ecc = reedSolomon(data, ECC_CODEWORDS);
        const { place, reserveDataLength } = buildMatrix(data.concat(ecc));
        if (reserveDataLength !== (DATA_CODEWORDS + ECC_CODEWORDS) * 8)
            return '';

        let best = null;
        let bestPenalty = Infinity;
        for (let mask = 0; mask < 8; mask++)
        {
            const candidate = place(mask);
            drawFormat(candidate, mask);
            const penalty = penaltyScore(candidate);
            if (penalty < bestPenalty)
            {
                bestPenalty = penalty;
                best = candidate;
            }
        }

        const quiet = 4;
        const view = SIZE + quiet * 2;
        let path = '';
        for (let y = 0; y < SIZE; y++)
        {
            for (let x = 0; x < SIZE; x++)
            {
                if (best[y][x])
                    path += `M${x + quiet} ${y + quiet}h1v1h-1z`;
            }
        }

        return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${view} ${view}" shape-rendering="crispEdges" role="img" aria-label="HomeKit QR code"><rect width="${view}" height="${view}" fill="#fff"/><path d="${path}" fill="#000"/></svg>`;
    }

    window.homedHomeKitQrSvg = qrSvg;
})();
