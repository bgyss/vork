"""Bake the immutable brushed dielectric volume with NumPy. Run beside the output."""
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np


def directional(view, axes, eta, x, disk_y):
    """Integrate flux lost on a VNDF draw. The sheet folds reflection through its plane."""
    stretched = view * axes
    length = np.linalg.norm(stretched)
    v = stretched / length
    t = np.array([-v[1], v[0], 0.])
    t = t / np.linalg.norm(t) if np.linalg.norm(t) else np.array([1., 0., 0.])
    y = .5 * ((1 - v[2]) * np.sqrt(1 - x*x) + (1 + v[2]) * disk_y)
    z = np.sqrt(np.maximum(0, 1 - x*x - y*y))
    h = (x[:, None]*t + y[:, None]*np.cross(v, t) + z[:, None]*v) * axes
    h /= np.linalg.norm(h, axis=1)[:, None]
    vh = np.clip(h @ view, 0, 1)

    def loss(light):
        cosine = np.maximum(light[..., 2], 0)
        denominator = cosine * length + view[2] * np.linalg.norm(light * axes, axis=-1)
        return 1 - cosine * (view[2] + length) / denominator

    reflection = loss(2 * vh[:, None] * h - view)
    # eta = 0 and infinity have unit Fresnel. A thin sheet has the same
    # single-scatter deficit on both branches at every optical index.
    transmitted_cos = np.sqrt(np.maximum(0, 1 - (1-vh[:, None]**2)/eta**2))
    rs = (vh[:, None]-eta*transmitted_cos)/(vh[:, None]+eta*transmitted_cos)
    rp = (eta*vh[:, None]-transmitted_cos)/(eta*vh[:, None]+transmitted_cos)
    fresnel = .5*(rs*rs + rp*rp)
    l = view/eta[:, None] - (vh[:, None]/eta-transmitted_cos)[:, :, None]*h[:, None, :]
    solid = np.mean(fresnel * reflection[:, None] + (1-fresnel)*loss(l), axis=0)
    sheet = np.mean(reflection)
    return np.r_[sheet, solid, sheet, sheet]


def pack(samples):
    # Uniform cubic Bernstein patches. Nonnegative control values keep the
    # interpolant bounded and its angular integral is the mean of its controls.
    curves = np.stack([samples[:, :, :, 3*i:3*i+4, :] for i in range(3)], axis=-2)
    curves = np.moveaxis(curves, 3, -1)  # roughness, anisotropy, cosine, sector, index, control
    a, u, v, b = np.moveaxis(curves, -1, 0)
    left, right = 27*u-8*a-b, 27*v-a-8*b
    controls = np.stack([a, np.clip((2*left-right)/18, 0, 1),
                         np.clip((2*right-left)/18, 0, 1), b], axis=-1).astype('<f2')
    # Cosine knots are mu=t^(3/2), so the normalized projected-solid-angle
    # measure 2*mu*dmu is 3*t^2*dt. Integrate each linear basis exactly.
    left = np.arange(16)/16
    right = left + 1/16
    mass = right**3-left**3
    rising = 16*(.75*(right**4-left**4)-left*mass)
    weights = np.r_[mass-rising, 0.] + np.r_[0., rising]
    means = np.einsum('m,ramsic->rai', weights, controls.astype(float))/12
    volume = np.zeros((45, 64, 64, 4), dtype='<f2')
    for index in range(34):
        opposite = 32-index if index<33 else index
        for sector in range(3):
            tile = index*3+sector
            z, y, x = (tile//21)*9, ((tile%21)//3)*9, (tile%3)*18
            volume[z:z+9,y:y+9,x:x+17] = controls[:, :, :, sector, index].transpose(1,0,2,3)
            volume[z:z+9,y:y+9,x+17,0] = means[:, :, index].T
            volume[z:z+9,y:y+9,x+17,1] = means[:, :, opposite].T
    return volume


def roughness_row(r):
    n = 8192
    i = np.arange(n)
    radical_inverse = sum(((i >> bit) & 1) / 2**(bit+1) for bit in range(13))
    radius = np.sqrt((i+.5)/n)
    x, y = radius*np.cos(2*np.pi*radical_inverse), radius*np.sin(2*np.pi*radical_inverse)
    q = np.arange(1,32)/32
    samples = np.zeros((9, 17, 10, 34))
    if r == 0:
        return samples
    for a in range(9):
        ratio = 1-a/8
        ax = (r/8)**2*np.sqrt(2/(1+ratio**2))
        axes = np.array([ax, max(.0001, ratio*ax), 1.])
        for m in range(17):
            mu = max(.0001, (m/16)**1.5)
            for p in range(10):
                phi = p*np.pi/18
                view = np.array([np.sqrt(1-mu*mu)*np.cos(phi), np.sqrt(1-mu*mu)*np.sin(phi), mu])
                samples[a,m,p] = directional(view, axes, q/(1-q), x, y)
    return samples


if __name__ == '__main__':
    with ProcessPoolExecutor(max_workers=8) as pool:
        samples = np.stack(list(pool.map(roughness_row, range(9))))
    packed = pack(samples)
    if not np.isfinite(packed).all():
        raise ValueError("nonfinite dielectric deficit")
    packed.tofile(Path(__file__).with_name('deficit.rgba16f'))
