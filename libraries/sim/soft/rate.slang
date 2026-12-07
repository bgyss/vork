// Implicit spring and dashpot in one constraint coordinate. gamma is the
// dimensionless ratio of viscous to elastic response over this substep.
float soft_damped_multiplier(float c, float change, float lambda, float alpha,
                             float inverseMass, float gamma) {
    if (inverseMass <= 0) return 0;
    return (-c - alpha*lambda - gamma*change) / ((1+gamma)*inverseMass + alpha);
}

// A surface damping rate acts on the effective mass of the strain mode.
float soft_multiplier(float c, float change, float lambda, float alpha,
                      float inverseMass, float h, float rate) {
    float gamma = inverseMass > 0 ? alpha*h*rate/inverseMass : 0;
    return soft_damped_multiplier(c, change, lambda, alpha, inverseMass, gamma);
}
